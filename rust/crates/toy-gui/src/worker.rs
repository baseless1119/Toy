use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Instant;

use runtime::{
    load_system_prompt_with_injection, ConfigLoader, ConversationRuntime, InjectionOptions,
    PermissionMode, PermissionPolicy, SessionTree, ToolError, ToolExecutor,
};

use crate::client::GuiApiClient;
use crate::settings::Settings;

#[cfg(test)]
#[path = "worker/batch_tests.rs"]
mod batch_tests;
#[cfg(test)]
#[path = "worker/loopback_tests.rs"]
mod loopback_tests;
mod queue;
pub use queue::{InputId, InputKind, TurnControl};

/// 计划步骤状态；由 `SubmitPlan` 工具输入和界面共用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStepStatus {
    Pending,
    InProgress,
    Completed,
}

impl PlanStepStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "待办",
            Self::InProgress => "进行中",
            Self::Completed => "已完成",
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct PlanStep {
    /// 稳定步骤标识；模型可以不带，由 GUI 生成并按 id 合并状态。
    #[serde(default)]
    pub id: String,
    pub title: String,
    pub status: PlanStepStatus,
}

#[derive(Debug, serde::Deserialize)]
struct PlanToolInput {
    steps: Vec<PlanStep>,
}

/// GUI 对一次计划请求的答复；`message` 会作为工具结果交回模型。
#[derive(Debug, Clone)]
pub struct PlanDecision {
    pub approved: bool,
    pub message: String,
}

/// 单次工具结果最多回传给模型的字符数，避免一次 `bash/read_file` 输出把上下文撑爆。
const MAX_TOOL_OUTPUT_CHARS: usize = 24_000;

// The legacy tools API resolves relative paths from the process working
// directory. Keep the directory switch and tool call atomic so concurrent
// sessions cannot execute in each other's project.

#[derive(Debug, Clone)]
pub enum UiEvent {
    Agent(runtime::AgentEvent),
    SkillDiagnostics(Vec<runtime::ResourceDiagnostic>),
    PermissionRequest {
        request: runtime::PermissionRequest,
        reply: Sender<runtime::PermissionPromptDecision>,
    },
    /// 模型通过 `SubmitPlan` 提交计划；由 GUI 决定是首次创建（弹窗等待批准）
    /// 还是更新既有计划的状态。
    PlanRequest {
        steps: Vec<PlanStep>,
        reply: Sender<PlanDecision>,
    },
    /// 上游临时失败后已安排重试，用于在界面上提示等待状态。
    RetryScheduled {
        attempt: u32,
        max_attempts: u32,
        delay_secs: u64,
        error: String,
    },
    ThinkingDelta(String),
    OwnerStarted {
        id: InputId,
        prompt: String,
        cancel: Arc<AtomicBool>,
    },
    InputRecorded {
        id: InputId,
        owner: InputId,
    },
    InputsDiscarded {
        ids: Vec<InputId>,
        reason: String,
    },
    OwnerFinished {
        id: InputId,
        incorporated: Vec<InputId>,
        tree: Option<SessionTree>,
        error: Option<String>,
        save_error: Option<String>,
    },
    SessionFinished {
        tree: Option<SessionTree>,
        error: Option<String>,
        save_error: Option<String>,
    },
}

pub struct TurnRequest {
    pub project_root: PathBuf,
    pub session_id: String,
    pub tree: SessionTree,
    pub settings: Settings,
    pub permission_mode: PermissionMode,
    pub user_input: String,
}

#[derive(Clone)]
pub(crate) struct EventSink {
    tx: Sender<UiEvent>,
    ctx: Option<eframe::egui::Context>,
}

impl EventSink {
    pub(crate) fn new(tx: Sender<UiEvent>, ctx: Option<eframe::egui::Context>) -> Self {
        Self { tx, ctx }
    }

    pub(crate) fn send(&self, event: UiEvent) -> Result<(), ()> {
        self.tx.send(event).map_err(|_| ())?;
        if let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
        Ok(())
    }
}

/// One Runtime owns the entire canonical-session batch. No lock covers provider,
/// tools, persistence or UI output; only host queue/ownership metadata is shared.
pub fn spawn_turn(request: TurnRequest, tx: Sender<UiEvent>, control: TurnControl) {
    spawn_turn_with_sink(request, EventSink::new(tx, None), control);
}

pub(crate) fn spawn_turn_notifying(
    request: TurnRequest,
    tx: Sender<UiEvent>,
    control: TurnControl,
    ctx: eframe::egui::Context,
) {
    spawn_turn_with_sink(request, EventSink::new(tx, Some(ctx)), control);
}

fn spawn_turn_with_sink(request: TurnRequest, sink: EventSink, control: TurnControl) {
    std::thread::spawn(move || {
        let checkpoint = Arc::new(std::sync::Mutex::new(runtime::TurnCheckpointRecorder::new(
            request.project_root.clone(),
            request.session_id.clone(),
            request.user_input.clone(),
        )));
        let prepared = control.token().and_then(|cancel| {
            prepare_conversation(
                &request,
                &sink,
                &cancel,
                Some(control.clone()),
                Arc::clone(&checkpoint),
            )
        });
        let mut conversation = match prepared {
            Ok(conversation) => conversation,
            Err(error) => {
                discard_inputs(&control, &sink, &error);
                let _ = sink.send(finish_unstarted(request, error));
                return;
            }
        };
        let mut prompter = GuiPermissionPrompter {
            tx: sink.clone(),
            granted_tools: HashSet::new(),
            control: control.clone(),
        };
        run_batch_with_checkpoint(
            &mut conversation,
            &request,
            &sink,
            &control,
            &mut prompter,
            Some(&checkpoint),
        );
    });
}

fn discard_inputs(control: &TurnControl, tx: &EventSink, reason: &str) {
    if let Ok(ids) = control.close() {
        if !ids.is_empty() {
            let _ = tx.send(UiEvent::InputsDiscarded {
                ids,
                reason: reason.into(),
            });
        }
    }
}

#[cfg(test)]
fn run_batch<C: runtime::ApiClient, T: ToolExecutor>(
    conversation: &mut ConversationRuntime<C, T>,
    request: &TurnRequest,
    tx: &Sender<UiEvent>,
    control: &TurnControl,
    prompter: &mut dyn runtime::PermissionPrompter,
) {
    let sink = EventSink::new(tx.clone(), None);
    run_batch_with_checkpoint(conversation, request, &sink, control, prompter, None);
}

fn run_batch_with_checkpoint<C: runtime::ApiClient, T: ToolExecutor>(
    conversation: &mut ConversationRuntime<C, T>,
    request: &TurnRequest,
    tx: &EventSink,
    control: &TurnControl,
    prompter: &mut dyn runtime::PermissionPrompter,
    checkpoint: Option<&Arc<std::sync::Mutex<runtime::TurnCheckpointRecorder>>>,
) {
    let mut owner = queue::Input {
        id: 0,
        prompt: request.user_input.clone(),
    };
    let mut batch_error = None;
    let mut final_event;
    loop {
        if let Some(cp) = checkpoint {
            if let Ok(mut recorder) = cp.lock() {
                recorder.reset(owner.prompt.clone());
            }
        }
        let (mut event, fatal) = run_owner(conversation, request, tx, control, prompter, owner);
        if let Some(cp) = checkpoint {
            if let Ok(mut recorder) = cp.lock() {
                let _ = recorder.commit();
            }
        }
        if let UiEvent::SessionFinished { error, .. } = &mut event {
            if batch_error.is_none() {
                batch_error.clone_from(error);
            }
            error.clone_from(&batch_error);
        }
        final_event = event;
        if fatal {
            discard_inputs(control, tx, "界面或队列观察失败；未执行的输入已停止");
            break;
        }
        match control.advance() {
            Ok(Some(next)) => owner = next,
            Ok(None) => break,
            Err(error) => {
                if let UiEvent::SessionFinished {
                    error: final_error, ..
                } = &mut final_event
                {
                    *final_error = Some(error);
                }
                break;
            }
        }
    }
    // All accepted work is finalized/discarded before this single settlement.
    let settled_context = runtime::RunContext::new(
        request.session_id.clone(),
        format!("gui-{}", std::process::id()),
        request.project_root.clone(),
    );
    conversation.notify_settled(&settled_context, &mut |event| {
        let _ = tx.send(UiEvent::Agent(event));
    });
    let _ = tx.send(final_event);
}

#[allow(clippy::too_many_lines)]
fn run_owner<C: runtime::ApiClient, T: ToolExecutor>(
    conversation: &mut ConversationRuntime<C, T>,
    request: &TurnRequest,
    tx: &EventSink,
    control: &TurnControl,
    prompter: &mut dyn runtime::PermissionPrompter,
    owner: queue::Input,
) -> (UiEvent, bool) {
    let token = match control.token() {
        Ok(token) => token,
        Err(error) => {
            return (
                finish_conversation(
                    conversation,
                    &request.project_root,
                    &request.session_id,
                    Some(error),
                ),
                true,
            );
        }
    };
    let context = runtime::RunContext::new(
        request.session_id.clone(),
        format!("gui-{}", std::process::id()),
        request.project_root.clone(),
    )
    .with_cancellation(token.clone());
    let mut output_failed = tx
        .send(UiEvent::OwnerStarted {
            id: owner.id,
            prompt: owner.prompt.clone(),
            cancel: token,
        })
        .is_err();
    if output_failed {
        context.cancel();
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = request.project_root.join(".toy/task-logs").join(format!(
        "turn-{}-{stamp}-{}.jsonl",
        std::process::id(),
        owner.id
    ));
    let journal = runtime::task_journal::TaskJournal::open(
        path,
        300,
        serde_json::json!({"session":request.session_id,"owner":owner.id}),
    );
    journal.record(serde_json::json!({"stage":"user_input","text":owner.prompt}));
    let mut poll_error = None;
    let result = conversation.run_turn_in_batch_with_steering(
        owner.prompt,
        Some(&mut *prompter),
        &context,
        &mut |event| {
            journal.event(&event);
            if tx.send(UiEvent::Agent(event)).is_err() {
                output_failed = true;
                context.cancel();
            }
        },
        &mut || match control.poll() {
            Ok(input) => input,
            Err(error) => {
                poll_error = Some(error);
                context.cancel();
                None
            }
        },
    );
    let recorded = control.recorded();
    if let Ok(ids) = &recorded {
        for &id in ids {
            if tx
                .send(UiEvent::InputRecorded {
                    id,
                    owner: owner.id,
                })
                .is_err()
            {
                output_failed = true;
            }
        }
    }
    // Output/observation failure must never bypass canonical persistence.
    let UiEvent::SessionFinished {
        tree,
        error,
        save_error,
    } = finish_conversation(
        conversation,
        &request.project_root,
        &request.session_id,
        poll_error
            .or_else(|| recorded.as_ref().err().cloned())
            .or_else(|| result.err().map(|error| error.to_string())),
    )
    else {
        unreachable!("canonical save result")
    };
    journal.record(serde_json::json!({"stage":"finished","error":error,"save_error":save_error}));
    let frozen = control.freeze(error, save_error.as_deref());
    let fatal = frozen.is_err() || output_failed;
    let error = frozen.unwrap_or_else(|error| save_error.clone().or(Some(error)));
    let event = UiEvent::OwnerFinished {
        id: owner.id,
        incorporated: recorded.unwrap_or_default(),
        tree: tree.clone(),
        error: error.clone(),
        save_error: save_error.clone(),
    };
    output_failed |= tx.send(event).is_err();
    (
        UiEvent::SessionFinished {
            tree,
            error,
            save_error,
        },
        fatal || output_failed,
    )
}

fn prepare_conversation(
    request: &TurnRequest,
    tx: &EventSink,
    cancel: &Arc<AtomicBool>,
    control: Option<TurnControl>,
    checkpoint: Arc<std::sync::Mutex<runtime::TurnCheckpointRecorder>>,
) -> Result<ConversationRuntime<GuiApiClient, GuiToolExecutor>, String> {
    let skills = runtime::ResourceLoader::new(&request.project_root).skill_index_from_environment();
    prepare_conversation_with_skills_and_checkpoint(
        request, tx, cancel, control, skills, checkpoint,
    )
}

#[cfg(test)]
fn prepare_conversation_with_skills(
    request: &TurnRequest,
    tx: &Sender<UiEvent>,
    cancel: &Arc<AtomicBool>,
    skills: runtime::SkillIndex,
) -> Result<ConversationRuntime<GuiApiClient, GuiToolExecutor>, String> {
    let checkpoint = Arc::new(std::sync::Mutex::new(runtime::TurnCheckpointRecorder::new(
        request.project_root.clone(),
        request.session_id.clone(),
        request.user_input.clone(),
    )));
    let sink = EventSink::new(tx.clone(), None);
    prepare_conversation_with_skills_and_checkpoint(
        request, &sink, cancel, None, skills, checkpoint,
    )
}

fn prepare_conversation_with_skills_and_checkpoint(
    request: &TurnRequest,
    tx: &EventSink,
    cancel: &Arc<AtomicBool>,
    control: Option<TurnControl>,
    skills: runtime::SkillIndex,
    checkpoint: Arc<std::sync::Mutex<runtime::TurnCheckpointRecorder>>,
) -> Result<ConversationRuntime<GuiApiClient, GuiToolExecutor>, String> {
    let mut extra_sections = Vec::new();
    if !skills.prompt.is_empty() {
        extra_sections.push(skills.prompt);
    }
    extra_sections.push(
        "计划执行约定：当用户要求“制定计划”“按计划执行”或类似任务时，必须调用 SubmitPlan 工具提交完整步骤列表（status 使用 pending/in_progress/completed），不要只输出文字计划。用户批准后请按步骤执行，并在开始或完成步骤时调用 SubmitPlan 只更新对应状态，不要重写计划列表；更新状态时尽量带上批准列表中的步骤 id，全部完成后把所有步骤标记为 completed。计划中只放你自己能完成和验证的步骤，禁止写入需要用户手动确认、手动测试或人工验收的步骤；执行中如果遇到这类环节，不要停下来询问，先自问「该任务是否阻塞流程，如果不阻塞请继续」，不阻塞就继续推进。"
            .to_string(),
    );
    let system_prompt = build_system_prompt(
        &request.project_root,
        &request.settings.model,
        &request.settings,
        &extra_sections,
    )
    .map_err(|error| format!("构建系统提示失败: {error}"))?;
    tx.send(UiEvent::SkillDiagnostics(skills.diagnostics))
        .map_err(|()| "Skill diagnostics receiver disconnected".to_string())?;
    let config = ConfigLoader::default_for(request.project_root.clone())
        .load()
        .map_err(|error| format!("读取项目配置失败: {error}"))?;
    let mcp = if request.settings.tool_tier == crate::settings::ToolTier::None {
        None
    } else {
        match tools::mcp_host::initialize(&request.project_root) {
            Ok(host) => Some(host),
            Err(error) => {
                eprintln!("[mcp] MCP 初始化失败: {error}");
                None
            }
        }
    };
    let mut features = config.feature_config().clone();
    let command = request.settings.verify_command.trim();
    if !command.is_empty() {
        features = features.with_verification_command(command.to_owned());
    }
    let client = GuiApiClient::new(&request.settings, tx.tx.clone(), cancel.clone())?
        .with_repaint(tx.ctx.clone())
        .with_mcp(mcp);
    let executor = GuiToolExecutor {
        agent_backend: client.agent_backend(request.permission_mode),
        cancel: cancel.clone(),
        control,
        project_root: request.project_root.clone(),
        redteam_enabled: request.settings.redteam_enabled,
        tx: tx.clone(),
        checkpoint,
    };
    let session = request
        .tree
        .restore_session()
        .map_err(|error| error.to_string())?;
    let cp_root = request.project_root.clone();
    let cp_session_id = request.session_id.clone();
    let reserved_output = match request.settings.parameters().output {
        0 => request.settings.max_tokens,
        configured => configured,
    } as usize;
    let mut conversation = ConversationRuntime::new_with_features(
        session,
        client,
        executor,
        permission_policy(request.permission_mode),
        system_prompt,
        features,
    )
    .with_context_window(request.settings.context_window as usize)
    .with_reserved_output_tokens(reserved_output)
    .with_tree_checkpoint(move |tree| {
        // 长任务每次工具迭代完成或压缩后增量原子落盘权威树，避免中途崩溃丢失进度。
        let _ = runtime::save_session_tree(&cp_root, &cp_session_id, tree);
    });
    conversation
        .resume_session_tree(request.tree.clone())
        .map_err(|error| error.to_string())?;
    if conversation.session_tree().active_model() != Some(request.settings.model.as_str()) {
        conversation.record_model_change(request.settings.model.clone());
    }
    Ok(conversation)
}

fn finish_unstarted(request: TurnRequest, error: String) -> UiEvent {
    let mut candidate = request.tree.clone();
    let save_error =
        runtime::save_session_state(&request.project_root, &request.session_id, &mut candidate)
            .err()
            .map(|error| error.to_string());
    UiEvent::SessionFinished {
        tree: Some(if save_error.is_none() {
            candidate
        } else {
            request.tree
        }),
        error: Some(error),
        save_error,
    }
}

fn finish_conversation<C: runtime::ApiClient, T: ToolExecutor>(
    conversation: &mut ConversationRuntime<C, T>,
    root: &std::path::Path,
    id: &str,
    error: Option<String>,
) -> UiEvent {
    let save_error = conversation
        .save_session_state(root, id)
        .err()
        .map(|error| error.to_string());
    UiEvent::SessionFinished {
        tree: Some(conversation.session_tree().clone()),
        error,
        save_error,
    }
}

fn build_system_prompt(
    project_root: &std::path::Path,
    model: &str,
    settings: &Settings,
    extra_sections: &[String],
) -> Result<Vec<String>, runtime::PromptBuildError> {
    let mut extra_sections = extra_sections.to_vec();
    extra_sections.push(if settings.redteam_enabled {
        "当前模式：红队小猫。仅在明确的安全测试任务中使用指挥流程，普通任务照常完成。"
    } else {
        "当前模式：普通。红队小猫模式已关闭；不要沿用历史对话里的红队指挥职责或角色标签，按当前任务正常工作。"
    }.to_string());
    load_system_prompt_with_injection(
        project_root.to_path_buf(),
        today(),
        std::env::consts::OS,
        "unknown",
        Some(model),
        InjectionOptions {
            file: &settings.inject_file,
            redteam_enabled: settings.redteam_enabled,
        },
        &extra_sections,
    )
}

/// 解析注入文件路径：支持 `~`（用户主目录）、绝对路径与项目相对路径。
pub(crate) fn injection_path(
    project_root: Option<&std::path::Path>,
    configured: &str,
) -> Option<std::path::PathBuf> {
    runtime::resolve_user_instructions_path(project_root, configured)
}

/// 把注入文件内容追加为系统提示的一节：核心设定常驻注入，
/// 详细设定只给出文件位置，由模型按需用 `read_file` 读取，避免每轮占用过多上下文。
#[cfg(test)]
pub(crate) fn injection_section(
    project_root: &std::path::Path,
    configured: &str,
) -> Option<String> {
    runtime::load_user_instructions(project_root, configured)
        .ok()
        .flatten()
        .map(|instructions| runtime::render_user_instructions(&instructions))
}

fn permission_policy(mode: PermissionMode) -> PermissionPolicy {
    tools::mvp_tool_specs()
        .into_iter()
        .fold(PermissionPolicy::new(mode), |policy, spec| {
            policy.with_tool_requirement(spec.name, spec.required_permission)
        })
}

struct GuiPermissionPrompter {
    tx: EventSink,
    granted_tools: HashSet<String>,
    control: TurnControl,
}

impl runtime::PermissionPrompter for GuiPermissionPrompter {
    fn decide(
        &mut self,
        request: &runtime::PermissionRequest,
    ) -> runtime::PermissionPromptDecision {
        if self.granted_tools.contains(&request.tool_name) {
            return runtime::PermissionPromptDecision::Allow;
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        if self
            .tx
            .send(UiEvent::PermissionRequest {
                request: request.clone(),
                reply: reply_tx,
            })
            .is_err()
        {
            return runtime::PermissionPromptDecision::Deny {
                reason: "权限确认界面已关闭".to_string(),
            };
        }
        let decision = loop {
            if self
                .control
                .token()
                .map_or(true, |token| token.load(Ordering::Acquire))
            {
                break runtime::PermissionPromptDecision::Deny {
                    reason: "权限确认已取消".into(),
                };
            }
            match reply_rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(decision) => break decision,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break runtime::PermissionPromptDecision::Deny {
                        reason: "权限确认界面已关闭".into(),
                    }
                }
            }
        };
        if matches!(decision, runtime::PermissionPromptDecision::AllowForSession) {
            self.granted_tools.insert(request.tool_name.clone());
            return runtime::PermissionPromptDecision::Allow;
        }
        decision
    }
}

struct CwdGuard(PathBuf);

impl Drop for CwdGuard {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.0);
    }
}

struct GuiToolExecutor {
    agent_backend: tools::AgentBackend,
    redteam_enabled: bool,
    cancel: Arc<AtomicBool>,
    control: Option<TurnControl>,
    project_root: PathBuf,
    tx: EventSink,
    checkpoint: Arc<std::sync::Mutex<runtime::TurnCheckpointRecorder>>,
}

impl ToolExecutor for GuiToolExecutor {
    fn execute_result_with_context(
        &mut self,
        tool_name: &str,
        input: &str,
        context: &runtime::RunContext,
    ) -> runtime::ToolResult {
        if tool_name == "SubmitPlan" {
            let started = Instant::now();
            let mut result = match self.submit_plan(input, context) {
                Ok(message) => runtime::ToolResult::success(message),
                Err(error) => {
                    let mut result = runtime::ToolResult::error(error.to_string());
                    result.cancelled = context.is_cancelled();
                    result
                }
            };
            result.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            return result;
        }
        if tool_name != "bash" {
            let started = Instant::now();
            let mut result = self
                .execute_with_context(tool_name, input, context)
                .map_or_else(
                    |error| runtime::ToolResult::error(error.to_string()),
                    runtime::ToolResult::success,
                );
            result.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            result.timed_out = context.is_timed_out();
            result.cancelled = context.is_cancelled() && !result.timed_out;
            result.is_error |= result.cancelled || result.timed_out;
            return result;
        }
        let started = Instant::now();
        let result = serde_json::from_str::<runtime::BashCommandInput>(input)
            .map_err(|error| format!("invalid bash input JSON: {error}"))
            .and_then(|command| {
                runtime::execute_bash_with_context(command, context)
                    .map_err(|error| error.to_string())
            });
        match result {
            Ok(output) => runtime::ToolResult::from_bash(
                output,
                u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            ),
            Err(error) => {
                let mut result = runtime::ToolResult::error(error);
                result.duration_ms =
                    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                result.cancelled = context.is_cancelled();
                result.timed_out = context.is_timed_out();
                result
            }
        }
    }

    fn execute_with_context(
        &mut self,
        tool_name: &str,
        input: &str,
        context: &runtime::RunContext,
    ) -> Result<String, ToolError> {
        if tool_name == "bash" {
            if context.is_cancelled() {
                return Err(ToolError::new("已停止生成"));
            }
            let value = serde_json::from_str::<serde_json::Value>(input)
                .map_err(|error| ToolError::new(format!("invalid tool input JSON: {error}")))?;
            let command: runtime::BashCommandInput = serde_json::from_value(value)
                .map_err(|error| ToolError::new(format!("invalid bash input: {error}")))?;
            let output = runtime::execute_bash_with_context(command, context)
                .map_err(|error| ToolError::new(error.to_string()))?;
            return Ok(runtime::ToolResult::from_bash(output, 0).output);
        }
        self.execute_in_project(tool_name, input, Some(context))
    }

    fn execute(&mut self, tool_name: &str, input: &str) -> Result<String, ToolError> {
        self.execute_in_project(tool_name, input, None)
    }

    fn supports_parallel_read_only(&self) -> bool {
        true
    }

    fn execute_read_only_batch(
        &mut self,
        calls: &[(&str, &str)],
        context: &runtime::RunContext,
    ) -> Vec<runtime::ToolResult> {
        const MAX_PARALLEL_READ_ONLY: usize = 8;
        let project_root = &self.project_root;
        let mut results = Vec::with_capacity(calls.len());
        for chunk in calls.chunks(MAX_PARALLEL_READ_ONLY) {
            std::thread::scope(|scope| {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|&(tool_name, input)| {
                        scope.spawn(move || {
                            execute_read_only_direct(project_root, tool_name, input, context)
                        })
                    })
                    .collect();
                for handle in handles {
                    results.push(
                        handle.join().unwrap_or_else(|_| {
                            runtime::ToolResult::error("read-only tool panicked")
                        }),
                    );
                }
            });
        }
        results
    }
}

/// 线程安全的只读工具直连执行：将路径显式解析到 `project_root`，不切换进程全局工作目录，
/// 从而支持多文件 `read_file` / `glob_search` / `grep_search` 真并发执行。
fn execute_read_only_direct(
    project_root: &std::path::Path,
    tool_name: &str,
    input: &str,
    context: &runtime::RunContext,
) -> runtime::ToolResult {
    let started = Instant::now();
    if context.is_cancelled() {
        let mut res = runtime::ToolResult::error("已停止生成");
        res.timed_out = context.is_timed_out();
        res.cancelled = !res.timed_out;
        return res;
    }
    let result: Result<String, String> = (|| {
        let value = serde_json::from_str::<serde_json::Value>(input)
            .map_err(|error| format!("invalid tool input JSON: {error}"))?;
        let resolve = |raw: &str| -> String {
            let p = std::path::Path::new(raw);
            if p.is_absolute() {
                raw.to_owned()
            } else {
                project_root.join(p).to_string_lossy().into_owned()
            }
        };
        match tool_name {
            "read_file" => {
                let raw_path = value
                    .get("path")
                    .or_else(|| value.get("file_path"))
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| "missing `path` argument".to_string())?;
                let offset = value
                    .get("offset")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| usize::try_from(v).ok());
                let limit = value
                    .get("limit")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| usize::try_from(v).ok());
                let output = runtime::read_file(&resolve(raw_path), offset, limit)
                    .map_err(|e| e.to_string())?;
                serde_json::to_string_pretty(&output).map_err(|e| e.to_string())
            }
            "glob_search" => {
                let pattern = value
                    .get("pattern")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| "missing `pattern` argument".to_string())?;
                let base = value
                    .get("path")
                    .and_then(serde_json::Value::as_str)
                    .map_or_else(|| project_root.to_string_lossy().into_owned(), resolve);
                let output =
                    runtime::glob_search(pattern, Some(&base)).map_err(|e| e.to_string())?;
                serde_json::to_string_pretty(&output).map_err(|e| e.to_string())
            }
            "grep_search" => {
                let mut grep: runtime::GrepSearchInput =
                    serde_json::from_value(value).map_err(|e| e.to_string())?;
                grep.path = Some(
                    grep.path
                        .as_deref()
                        .map_or_else(|| project_root.to_string_lossy().into_owned(), resolve),
                );
                let output = runtime::grep_search(&grep).map_err(|e| e.to_string())?;
                serde_json::to_string_pretty(&output).map_err(|e| e.to_string())
            }
            other => Err(format!("unsupported read-only batch tool: {other}")),
        }
    })();
    let mut tool_result = match result {
        Ok(output) => {
            runtime::ToolResult::success(cap_tool_output(project_root, tool_name, &output))
        }
        Err(error) => runtime::ToolResult::error(cap_tool_output(project_root, tool_name, &error)),
    };
    tool_result.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    tool_result.timed_out = context.is_timed_out();
    tool_result.cancelled = context.is_cancelled() && !tool_result.timed_out;
    tool_result.is_error |= tool_result.cancelled || tool_result.timed_out;
    tool_result
}

impl GuiToolExecutor {
    /// `SubmitPlan` 完全由 GUI 接管：首次提交弹窗等待用户批准，之后只更新状态。
    fn submit_plan(&self, input: &str, context: &runtime::RunContext) -> Result<String, ToolError> {
        let parsed: PlanToolInput = serde_json::from_str(input)
            .map_err(|error| ToolError::new(format!("invalid plan input JSON: {error}")))?;
        if parsed.steps.is_empty() {
            return Err(ToolError::new("计划至少需要一个步骤"));
        }
        if parsed.steps.iter().any(|step| step.title.trim().is_empty()) {
            return Err(ToolError::new("计划步骤标题不能为空"));
        }
        let (reply, receiver) = mpsc::channel();
        self.tx
            .send(UiEvent::PlanRequest {
                steps: parsed.steps,
                reply,
            })
            .map_err(|()| ToolError::new("计划确认界面已关闭，计划未生效"))?;
        loop {
            if context.is_cancelled() {
                return Err(ToolError::new("已停止生成"));
            }
            match receiver.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(decision) if decision.approved => return Ok(decision.message),
                Ok(decision) => return Err(ToolError::new(decision.message)),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(ToolError::new("计划确认界面已关闭，计划未生效"));
                }
            }
        }
    }

    fn execute_in_project(
        &self,
        tool_name: &str,
        input: &str,
        context: Option<&runtime::RunContext>,
    ) -> Result<String, ToolError> {
        let cancelled = || match context {
            Some(context) => context.is_cancelled(),
            None => self
                .control
                .as_ref()
                .and_then(|control| control.token().ok())
                .map_or_else(
                    || self.cancel.load(Ordering::Acquire),
                    |token| token.load(Ordering::Acquire),
                ),
        };
        if cancelled() {
            return Err(ToolError::new("已停止生成"));
        }
        // MCP processes already run in their project's directory. Waiting on
        // their pipes must not block built-in tools in every other project.
        if let Some(host) = self.agent_backend.mcp_host() {
            let result = match context {
                Some(context) => host.execute_with_context(tool_name, input, context),
                None => host.execute(tool_name, input),
            };
            if let Some(result) = result {
                return result
                    .map(|output| cap_tool_output(&self.project_root, tool_name, &output))
                    .map_err(|error| {
                        ToolError::new(cap_tool_output(&self.project_root, tool_name, &error))
                    });
            }
        }
        let value = serde_json::from_str::<serde_json::Value>(input)
            .map_err(|error| ToolError::new(format!("invalid tool input JSON: {error}")))?;
        if matches!(tool_name, "edit_file" | "write_file") {
            if let Some(target_path) = ["path", "file_path", "filePath"]
                .iter()
                .find_map(|key| value.get(key).and_then(serde_json::Value::as_str))
            {
                if let Ok(mut recorder) = self.checkpoint.lock() {
                    recorder.record_before_mutation(target_path);
                }
            }
        }
        if let Some(result) =
            tools::execute_tool_in_cwd_with_context(&self.project_root, tool_name, &value, context)
        {
            return match result {
                Ok(output) => Ok(cap_tool_output(&self.project_root, tool_name, &output)),
                Err(error) => Err(ToolError::new(cap_tool_output(
                    &self.project_root,
                    tool_name,
                    &error,
                ))),
            };
        }
        let _guard = tools::cancellable_project_lock(cancelled)?;
        if cancelled() {
            return Err(ToolError::new("已停止生成"));
        }
        let previous_dir = std::env::current_dir()
            .map_err(|error| ToolError::new(format!("读取当前目录失败: {error}")))?;
        std::env::set_current_dir(&self.project_root)
            .map_err(|error| ToolError::new(format!("切换项目目录失败: {error}")))?;
        let cwd_guard = CwdGuard(previous_dir.clone());
        let result = tools::execute_tool_with_redteam_mode(
            tool_name,
            &value,
            self.redteam_enabled,
            Some(&self.agent_backend),
        );
        std::mem::forget(cwd_guard);
        let restore_result = std::env::set_current_dir(previous_dir);
        if let Err(error) = restore_result {
            return Err(ToolError::new(format!("恢复工作目录失败: {error}")));
        }
        match result {
            Ok(output) => Ok(cap_tool_output(&self.project_root, tool_name, &output)),
            Err(error) => Err(ToolError::new(cap_tool_output(
                &self.project_root,
                tool_name,
                &error,
            ))),
        }
    }
}

static OFFLOAD_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
const MAX_RETAINED_OFFLOAD_FILES: usize = 50;

fn offload_tool_output(
    project_root: &std::path::Path,
    tool_name: &str,
    output: &str,
) -> Option<PathBuf> {
    let dir = project_root.join(".toy").join("tool-outputs");
    std::fs::create_dir_all(&dir).ok()?;
    prune_offloaded_outputs(&dir, MAX_RETAINED_OFFLOAD_FILES);
    let safe_name: String = tool_name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let seq = OFFLOAD_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!("{safe_name}-{stamp}-{seq}.txt"));
    std::fs::write(&path, output).ok()?;
    Some(path)
}

fn prune_offloaded_outputs(dir: &std::path::Path, max_keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return None;
            }
            let modified = entry
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok())
                .unwrap_or(std::time::UNIX_EPOCH);
            Some((modified, path))
        })
        .collect();
    if files.len() < max_keep {
        return;
    }
    files.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    for (_, stale) in files.into_iter().skip(max_keep.saturating_sub(1)) {
        let _ = std::fs::remove_file(stale);
    }
}

fn cap_tool_output(project_root: &std::path::Path, tool_name: &str, output: &str) -> String {
    if output.len() <= MAX_TOOL_OUTPUT_CHARS {
        return output.to_string();
    }
    let total = output.chars().count();
    if total <= MAX_TOOL_OUTPUT_CHARS {
        return output.to_string();
    }
    if tool_name == "read_file" {
        // 读文件保头，并提示用 offset 续读，避免丢失开头内容。
        let prefix_end = output
            .char_indices()
            .nth(MAX_TOOL_OUTPUT_CHARS)
            .map_or(output.len(), |(index, _)| index);
        let truncated = &output[..prefix_end];
        return format!(
            "{truncated}\n\n[输出过长，已截断：共 {total} 字符，仅保留前 {MAX_TOOL_OUTPUT_CHARS} 字符。可用 read_file 的 offset 参数继续读取后续内容。]"
        );
    }
    // 其它工具（grep/glob/MCP 等）先落盘完整结果，再保留头尾预览并给出按需查阅路径。
    let total_lines = output.bytes().filter(|&b| b == b'\n').count() + 1;
    let offloaded = offload_tool_output(project_root, tool_name, output);
    let head = MAX_TOOL_OUTPUT_CHARS / 3;
    let tail = MAX_TOOL_OUTPUT_CHARS - head;
    let prefix_end = output
        .char_indices()
        .nth(head)
        .map_or(output.len(), |(index, _)| index);
    let suffix_start = if tail == 0 {
        output.len()
    } else {
        output
            .char_indices()
            .rev()
            .nth(tail - 1)
            .map_or(0, |(index, _)| index)
    };
    let prefix = &output[..prefix_end];
    let suffix = &output[suffix_start..];
    let pointer = offloaded.map_or_else(String::new, |path| {
        format!(
            "；完整输出已保存至 {}（共 {total_lines} 行，可用 read_file 配合 offset/limit 查阅）",
            path.display()
        )
    });
    format!(
        "{prefix}\n\n[输出过长，已截断：共 {total} 字符，保留前 {head} 与后 {tail} 字符{pointer}]\n\n{suffix}"
    )
}

fn today() -> String {
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    format!(
        "{:04}-{:02}-{:02}",
        now.year(),
        u8::from(now.month()),
        now.day()
    )
}

#[cfg(test)]
#[path = "worker_state_tests.rs"]
mod state_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("toy-inject-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn cancelled_and_expired_gui_tools_do_not_write_files() {
        let root = temp_dir("cancelled-tools");
        let path = root.join("unexpected.txt");
        let input = serde_json::json!({"path": path, "content": "must not be written"}).to_string();
        let (tx, _rx) = mpsc::channel();
        let mut executor = GuiToolExecutor {
            agent_backend: tools::AgentBackend::new(
                api::AnthropicClient::new("fixture"),
                "fixture".into(),
                128,
                runtime::PermissionMode::DangerFullAccess,
            ),
            redteam_enabled: false,
            cancel: Arc::new(AtomicBool::new(false)),
            control: None,
            project_root: root.clone(),
            tx: EventSink::new(tx, None),
            checkpoint: Arc::new(std::sync::Mutex::new(runtime::TurnCheckpointRecorder::new(
                root.clone(),
                "cancelled".into(),
                "test".into(),
            ))),
        };
        for timeout in [false, true] {
            let mut context = runtime::RunContext::new("test", "cancelled", root.clone());
            if timeout {
                context = context.with_timeout(std::time::Duration::ZERO);
            } else {
                context.cancel();
            }
            let result = executor.execute_result_with_context("write_file", &input, &context);
            assert!(result.is_error, "{result:?}");
            assert_eq!(result.cancelled, !timeout, "{result:?}");
            assert_eq!(result.timed_out, timeout, "{result:?}");
            assert!(!path.exists(), "cancelled tool wrote a file");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn gui_mode_switch_rebuilds_prompt_without_losing_host_sections() {
        let dir = temp_dir("mode");
        std::fs::write(dir.join("profile.md"),
            "<!-- persona -->\nGUI_PERSONA\n<!-- redteam -->\nGUI_COMMANDER\n<!-- guard -->\nGUI_GUARD"
        ).unwrap();
        let mut settings = Settings {
            inject_file: "profile.md".into(),
            ..Settings::default()
        };
        for enabled in [false, true, false] {
            settings.redteam_enabled = enabled;
            let prompt =
                build_system_prompt(&dir, "fixture-model", &settings, &["GUI_SKILLS".into()])
                    .unwrap();
            let text = prompt.join("\n");
            assert_eq!(text.contains("GUI_COMMANDER"), enabled);
            assert_eq!(text.contains("红队小猫模式已关闭"), !enabled);
            assert!(text.contains("GUI_SKILLS"));
            assert!(prompt.first().unwrap().contains("GUI_PERSONA"));
            assert!(prompt.last().unwrap().contains("GUI_GUARD"));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn injection_section_contains_full_file_content() {
        let dir = temp_dir("content");
        std::fs::write(
            dir.join("test.md"),
            "你是豆沙包，用幽默的方式回答。\n\n第二段规则。",
        )
        .expect("write file");
        let section = injection_section(&dir, "test.md").expect("section exists");
        assert!(section.contains("你是豆沙包，用幽默的方式回答。"));
        assert!(section.contains("第二段规则。"));
        assert!(section.contains("<active_user_profile>"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn injection_section_splits_core_and_detail() {
        let dir = temp_dir("split");
        std::fs::write(
            dir.join("test.md"),
            "你是豆沙包，用幽默的方式回答。\n<!-- detail -->\n口头禅是“软软”。\n",
        )
        .expect("write file");
        let section = injection_section(&dir, "test.md").expect("section exists");
        assert!(section.contains("你是豆沙包，用幽默的方式回答。"));
        assert!(!section.contains("口头禅是"));
        assert!(section.contains("read_file"));
        assert!(section.contains("test.md"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn split_injection_supports_chinese_marker_and_core_only_file() {
        let (core, detail) =
            runtime::split_user_instructions("核心一。\n  <!-- 详细 -->  \n细节一。");
        assert_eq!(core, "核心一。");
        assert_eq!(detail.as_deref(), Some("细节一。"));
        let (core, detail) = runtime::split_user_instructions("没有标记的内容。");
        assert_eq!(core, "没有标记的内容。");
        assert!(detail.is_none());
        let (core, detail) = runtime::split_user_instructions("<!-- detail -->\n只有细节。");
        assert_eq!(core, "");
        assert_eq!(detail.as_deref(), Some("只有细节。"));
    }

    #[test]
    fn injection_section_ignores_missing_or_blank_files() {
        let dir = temp_dir("blank");
        assert!(injection_section(&dir, "missing.md").is_none());
        std::fs::write(dir.join("empty.md"), "  \n\n").expect("write file");
        assert!(injection_section(&dir, "empty.md").is_none());
        assert!(injection_section(&dir, "  ").is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn injection_path_expands_home() {
        let home = runtime::home_dir().expect("home dir");
        assert_eq!(
            injection_path(None, "~/.toy/inject.md"),
            Some(home.join(".toy/inject.md"))
        );
    }

    #[test]
    fn injection_path_supports_absolute_and_relative() {
        let root = std::path::Path::new("C:/work/project");
        assert_eq!(
            injection_path(Some(root), "test.md"),
            Some(root.join("test.md"))
        );
        let absolute = std::env::temp_dir().join("inject.md");
        assert_eq!(
            injection_path(Some(root), &absolute.display().to_string()),
            Some(absolute)
        );
        assert_eq!(injection_path(Some(root), ""), None);
    }

    #[test]
    fn cap_tool_output_offloads_oversized_non_read_output_to_disk() {
        let dir = temp_dir("offload");
        let huge = format!("HEAD_MARKER\n{}\nTAIL_MARKER", "x\n".repeat(20_000));
        let capped = super::cap_tool_output(&dir, "grep_search", &huge);
        assert!(capped.contains("HEAD_MARKER"));
        assert!(capped.contains("TAIL_MARKER"));
        assert!(capped.contains("完整输出已保存至"));
        let offload_dir = dir.join(".toy").join("tool-outputs");
        let entries: Vec<_> = std::fs::read_dir(&offload_dir)
            .expect("offload dir")
            .collect::<Result<_, _>>()
            .expect("entries");
        assert_eq!(entries.len(), 1);
        assert_eq!(
            std::fs::read_to_string(entries[0].path()).expect("read offloaded"),
            huge
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn execute_read_only_direct_resolves_relative_paths_without_changing_cwd() {
        let dir = temp_dir("parallel-read");
        std::fs::write(dir.join("alpha.txt"), "hello alpha\n").expect("write alpha");
        std::fs::write(dir.join("beta.txt"), "hello beta\n").expect("write beta");
        let context = runtime::RunContext::detached();
        let r1 = super::execute_read_only_direct(
            &dir,
            "read_file",
            "{\"path\":\"alpha.txt\"}",
            &context,
        );
        let r2 = super::execute_read_only_direct(
            &dir,
            "grep_search",
            "{\"pattern\":\"beta\",\"output_mode\":\"content\"}",
            &context,
        );
        assert!(!r1.is_error && r1.output.contains("hello alpha"));
        assert!(!r2.is_error && r2.output.contains("hello beta"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
