use std::collections::BTreeMap;
use std::fmt::{Display, Formatter};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

use crate::bash::{execute_bash_with_context, BashCommandInput, BashCommandOutput};
use crate::compact::{
    build_summary_prompt_for_window, compact_session, compact_session_with_summary,
    estimate_session_tokens, estimate_text_tokens, truncate_oversized_tool_results, truncate_tail,
    CompactionConfig, CompactionResult,
};
use crate::config::RuntimeFeatureConfig;
use crate::hooks::{HookRunResult, HookRunner};
use crate::permissions::{PermissionOutcome, PermissionPolicy, PermissionPrompter};
use crate::session::{ContentBlock, ConversationMessage, MessageRole, Session};
use crate::usage::{TokenUsage, UsageTracker};

const DEFAULT_AUTO_COMPACTION_INPUT_TOKENS_THRESHOLD: u32 = 200_000;
const AUTO_COMPACTION_THRESHOLD_ENV_VAR: &str = "TOY_AUTO_COMPACT_INPUT_TOKENS";
const VERIFICATION_COMMAND_ENV_VAR: &str = "TOY_VERIFY_COMMAND";
const VERIFICATION_MAX_RETRIES_ENV_VAR: &str = "TOY_VERIFY_RETRIES";
const DEFAULT_VERIFICATION_MAX_RETRIES: usize = 2;
const VERIFICATION_TIMEOUT_MS: u64 = 120_000;
const MAX_VERIFICATION_OUTPUT_CHARS: usize = 4_000;
const MUTATING_TOOLS: &[&str] = &["write_file", "edit_file", "NotebookEdit"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiRequest {
    pub system_prompt: Vec<String>,
    pub messages: Vec<ConversationMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssistantEvent {
    TextDelta(String),
    ToolUse {
        id: String,
        name: String,
        input: String,
    },
    Usage(TokenUsage),
    MessageStop,
}

/// Per-run metadata and cooperative cancellation state shared by runtime
/// middleware and hosts.
#[derive(Debug, Clone)]
pub struct RunContext {
    session_id: String,
    run_id: String,
    cwd: PathBuf,
    cancellation: Arc<AtomicBool>,
    deadline: Option<Instant>,
}

impl RunContext {
    #[must_use]
    pub fn new(session_id: impl Into<String>, run_id: impl Into<String>, cwd: PathBuf) -> Self {
        Self {
            session_id: session_id.into(),
            run_id: run_id.into(),
            cwd,
            cancellation: Arc::new(AtomicBool::new(false)),
            deadline: None,
        }
    }

    #[must_use]
    pub fn detached() -> Self {
        Self::new("", "", std::env::current_dir().unwrap_or_default())
    }

    #[must_use]
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    #[must_use]
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    #[must_use]
    pub fn cwd(&self) -> &std::path::Path {
        &self.cwd
    }

    #[must_use]
    pub fn with_deadline(mut self, deadline: Instant) -> Self {
        self.deadline = Some(deadline);
        self
    }

    #[must_use]
    pub fn with_timeout(self, timeout: Duration) -> Self {
        self.with_deadline(Instant::now() + timeout)
    }

    /// Creates a context sharing cancellation with an existing host token.
    #[must_use]
    pub fn with_cancellation(mut self, cancellation: Arc<AtomicBool>) -> Self {
        self.cancellation = cancellation;
        self
    }

    pub fn cancel(&self) {
        self.cancellation.store(true, Ordering::Release);
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancellation.load(Ordering::Acquire) || self.is_timed_out()
    }

    #[must_use]
    pub fn is_timed_out(&self) -> bool {
        self.deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
    }
}

/// Unified, transport-independent events emitted by an Agent turn.
///
/// `AssistantEvent` remains the provider-facing stream format. `AgentEvent` is
/// intended for GUI, CLI, RPC, and extensions, so those consumers do not need
/// to understand a specific provider protocol.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum AgentEvent {
    AgentStart,
    /// One low-level run ended. More work (retry, compaction, or queued
    /// messages) may still start before `AgentSettled`.
    AgentEnd,
    TurnStart,
    TextDelta(String),
    ContextBudget {
        used_tokens: usize,
        context_window: usize,
        utilization_percent: usize,
        needs_compaction: bool,
    },
    ToolCallStart {
        id: String,
        name: String,
        input: String,
    },
    ToolCallUpdate {
        id: String,
        update: String,
    },
    ToolCallEnd {
        id: String,
        output: String,
        stdout: String,
        stderr: String,
        exit_code: Option<i32>,
        content_blocks: Vec<String>,
        is_error: bool,
        duration_ms: u64,
        cancelled: bool,
        timed_out: bool,
    },
    VerificationStart {
        command: String,
    },
    VerificationEnd {
        command: String,
        success: bool,
        output: String,
    },
    CompactionStart,
    CompactionEnd {
        removed_message_count: usize,
    },
    TurnEnd,
    AgentSettled,
    AgentError(String),
}

impl AgentEvent {
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::AgentSettled | Self::AgentError(_))
    }

    /// Maps a provider stream event into the common runtime event model.
    #[must_use]
    pub fn from_assistant_event(event: AssistantEvent) -> Option<Self> {
        match event {
            AssistantEvent::TextDelta(text) => Some(Self::TextDelta(text)),
            AssistantEvent::ToolUse { id, name, input } => {
                Some(Self::ToolCallStart { id, name, input })
            }
            AssistantEvent::Usage(_) | AssistantEvent::MessageStop => None,
        }
    }
}

pub trait ApiClient {
    fn take_display_thinking(&mut self) -> String {
        String::new()
    }

    fn stream(&mut self, request: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError>;

    /// Context-aware entry point. Existing providers remain source-compatible;
    /// providers that support cancellation or deadlines can override it.
    fn stream_with_context(
        &mut self,
        request: ApiRequest,
        _context: &RunContext,
    ) -> Result<Vec<AssistantEvent>, RuntimeError> {
        self.stream(request)
    }

    /// 专用于生成压缩摘要的请求。默认走普通流；支持工具调用的 provider 应
    /// 覆写此方法以禁用工具，避免模型在摘要时发起工具调用而拿不到纯文本摘要。
    fn stream_summary(
        &mut self,
        request: ApiRequest,
        context: &RunContext,
    ) -> Result<Vec<AssistantEvent>, RuntimeError> {
        self.stream_with_context(request, context)
    }

    /// Emits display-only text fragments as they arrive. The returned events
    /// remain the authoritative complete response; previews must never rebuild
    /// history, particularly when a stream fails or is cancelled. Providers
    /// should emit each fragment exactly once, without cumulative snapshots.
    /// Legacy providers replay their buffered fragments after completion.
    fn stream_with_text_events(
        &mut self,
        request: ApiRequest,
        context: &RunContext,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<Vec<AssistantEvent>, RuntimeError> {
        let events = self.stream_with_context(request, context)?;
        for event in &events {
            if let AssistantEvent::TextDelta(text) = event {
                on_text(text);
            }
        }
        Ok(events)
    }
}

pub trait ToolExecutor {
    fn execute(&mut self, tool_name: &str, input: &str) -> Result<String, ToolError>;

    /// Context-aware entry point for cancellable and time-limited tools.
    fn execute_with_context(
        &mut self,
        tool_name: &str,
        input: &str,
        _context: &RunContext,
    ) -> Result<String, ToolError> {
        self.execute(tool_name, input)
    }

    /// Structured result entry point. Existing tools remain source-compatible;
    /// advanced executors can override this to report cancellation, timeout,
    /// duration, or richer output without changing the legacy method.
    fn execute_result_with_context(
        &mut self,
        tool_name: &str,
        input: &str,
        context: &RunContext,
    ) -> ToolResult {
        let started = Instant::now();
        let result = self.execute_with_context(tool_name, input, context);
        let mut tool_result = match result {
            Ok(output) => ToolResult::success(output),
            Err(error) => ToolResult::error(error.to_string()),
        };
        tool_result.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if tool_result.stdout.is_empty() && !tool_result.output.is_empty() {
            tool_result.stdout = tool_result.output.clone();
        }
        if context.is_timed_out() {
            tool_result.timed_out = true;
            tool_result.is_error = true;
        } else if context.is_cancelled() {
            tool_result.cancelled = true;
            tool_result.is_error = true;
        }
        tool_result
    }

    /// Returns `true` if this executor's `execute_read_only_batch` actually runs
    /// read-only calls concurrently and safely handles shared cancellation.
    /// Defaults to `false` so sequential executors keep strict per-call cancellation checks.
    fn supports_parallel_read_only(&self) -> bool {
        false
    }

    /// Executes a batch of pure read-only tool calls (e.g. `read_file`, `glob_search`,
    /// `grep_search`) and returns results in the exact input order.
    fn execute_read_only_batch(
        &mut self,
        calls: &[(&str, &str)],
        context: &RunContext,
    ) -> Vec<ToolResult> {
        calls
            .iter()
            .map(|(tool_name, input)| {
                if context.is_cancelled() {
                    let mut skipped = ToolResult::error("Tool execution skipped: run interrupted");
                    skipped.timed_out = context.is_timed_out();
                    skipped.cancelled = !skipped.timed_out;
                    return skipped;
                }
                self.execute_result_with_context(tool_name, input, context)
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    pub output: String,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
    pub content_blocks: Vec<String>,
    pub is_error: bool,
    pub cancelled: bool,
    pub timed_out: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct ToolDiagnostics {
    stdout: String,
    stderr: String,
    exit_code: Option<i32>,
    content_blocks: Vec<String>,
    duration_ms: u64,
    cancelled: bool,
    timed_out: bool,
}

impl ToolResult {
    #[must_use]
    pub fn from_bash(output: BashCommandOutput, duration_ms: u64) -> Self {
        let is_error = output.interrupted
            || output
                .return_code_interpretation
                .as_deref()
                .is_some_and(|code| !code.ends_with('0'));
        let timed_out = output.return_code_interpretation.as_deref() == Some("timeout");
        // 回传给模型的是有界精简文本（保尾部错误与落盘路径），完整 stdout/stderr
        // 仍保留在诊断字段里供界面展示，避免一次大输出撑爆上下文。
        let rendered = render_bash_output(&output);
        Self {
            output: rendered,
            stdout: output.stdout,
            stderr: output.stderr,
            exit_code: output.exit_code,
            content_blocks: output.structured_content.map_or_else(Vec::new, |blocks| {
                blocks.into_iter().map(|block| block.to_string()).collect()
            }),
            is_error,
            cancelled: output.interrupted && !timed_out,
            timed_out,
            duration_ms,
        }
    }

    #[must_use]
    pub fn success(output: impl Into<String>) -> Self {
        let output = output.into();
        Self {
            stdout: output.clone(),
            output,
            stderr: String::new(),
            exit_code: None,
            content_blocks: Vec::new(),
            is_error: false,
            cancelled: false,
            timed_out: false,
            duration_ms: 0,
        }
    }

    #[must_use]
    pub fn error(output: impl Into<String>) -> Self {
        let output = output.into();
        Self {
            stderr: output.clone(),
            output,
            stdout: String::new(),
            exit_code: None,
            content_blocks: Vec::new(),
            is_error: true,
            cancelled: false,
            timed_out: false,
            duration_ms: 0,
        }
    }
}

/// 单次 bash 输出回传给模型的字符上限。
const MAX_BASH_OUTPUT_CHARS: usize = 24_000;

/// 把 bash 结果渲染成有界精简文本：退出码 + stdout（保尾）+ stderr（保尾）
/// + 落盘路径回查提示。不再整体 pretty-JSON，避免保头截断丢掉尾部错误与路径。
fn render_bash_output(output: &BashCommandOutput) -> String {
    let mut parts = Vec::new();
    if let Some(code) = output.exit_code {
        parts.push(format!("exit_code: {code}"));
    }
    if let Some(interpretation) = &output.return_code_interpretation {
        if interpretation != "success" {
            parts.push(format!("status: {interpretation}"));
        }
    }
    if let Some(task_id) = &output.background_task_id {
        parts.push(format!("background_task_id: {task_id}"));
    }
    if !output.stdout.is_empty() {
        parts.push(format!(
            "[stdout]\n{}",
            truncate_tail(&output.stdout, 16_000, 1_000)
        ));
    }
    if !output.stderr.is_empty() {
        parts.push(format!(
            "[stderr]\n{}",
            truncate_tail(&output.stderr, 4_000, 500)
        ));
    }
    if let Some(path) = &output.raw_output_path {
        parts.push(format!(
            "[full output saved to: {path}]\nUse read_file on this path to inspect the complete output."
        ));
    }
    if output.structured_content.is_some() {
        parts.push("[structured content attached]".to_string());
    }
    let rendered = parts.join("\n");
    truncate_tail(&rendered, MAX_BASH_OUTPUT_CHARS, 1_000)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError {
    message: String,
}

impl ToolError {
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl Display for ToolError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ToolError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeError {
    message: String,
}

impl RuntimeError {
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl Display for RuntimeError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for RuntimeError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnSummary {
    pub assistant_messages: Vec<ConversationMessage>,
    pub tool_results: Vec<ConversationMessage>,
    pub iterations: usize,
    pub usage: TokenUsage,
    pub auto_compaction: Option<AutoCompactionEvent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoCompactionEvent {
    pub removed_message_count: usize,
}

type TreeCheckpointCallback = Box<dyn FnMut(&crate::SessionTree)>;

pub struct ConversationRuntime<C, T> {
    session: Session,
    session_tree: crate::SessionTree,
    api_client: C,
    tool_executor: T,
    permission_policy: PermissionPolicy,
    system_prompt: Vec<String>,
    max_iterations: usize,
    usage_tracker: UsageTracker,
    hook_runner: HookRunner,
    auto_compaction_input_tokens_threshold: u32,
    /// 模型上下文窗口（token）。大于 0 时启用循环内自动压缩与模型摘要；
    /// 为 0 时保持旧行为，仅依赖轮末阈值压缩与宿主侧请求裁剪。
    context_window: usize,
    /// 本次请求预留的回复上限（token）；0 表示按窗口比例自动推算。
    reserved_output_tokens: usize,
    /// 工具定义估算占用（token）；0 表示使用默认估算值。
    tool_definition_tokens: usize,
    verification_command: Option<String>,
    verification_max_retries: usize,
    extensions: crate::ExtensionRuntime,
    /// 长任务增量落盘回调：每次完成工具迭代或压缩后触发，避免崩溃丢失中间进度。
    tree_checkpoint: Option<TreeCheckpointCallback>,
}

impl<C, T> ConversationRuntime<C, T>
where
    C: ApiClient,
    T: ToolExecutor,
{
    #[must_use]
    pub fn new(
        session: Session,
        api_client: C,
        tool_executor: T,
        permission_policy: PermissionPolicy,
        system_prompt: Vec<String>,
    ) -> Self {
        Self::new_with_features(
            session,
            api_client,
            tool_executor,
            permission_policy,
            system_prompt,
            RuntimeFeatureConfig::default(),
        )
    }

    #[must_use]
    #[allow(clippy::needless_pass_by_value)]
    pub fn new_with_features(
        session: Session,
        api_client: C,
        tool_executor: T,
        permission_policy: PermissionPolicy,
        system_prompt: Vec<String>,
        feature_config: RuntimeFeatureConfig,
    ) -> Self {
        let usage_tracker = UsageTracker::from_session(&session);
        let verification_command = verification_command_from_env()
            .or_else(|| feature_config.verification_command().map(ToOwned::to_owned));
        Self {
            session_tree: crate::SessionTree::from_linear_session(&session),
            session,
            api_client,
            tool_executor,
            permission_policy,
            system_prompt,
            max_iterations: usize::MAX,
            usage_tracker,
            hook_runner: HookRunner::from_feature_config(&feature_config),
            auto_compaction_input_tokens_threshold: auto_compaction_threshold_from_env(),
            context_window: 0,
            reserved_output_tokens: 0,
            tool_definition_tokens: 0,
            verification_command,
            verification_max_retries: verification_max_retries_from_env(),
            extensions: crate::ExtensionRuntime::default(),
            tree_checkpoint: None,
        }
    }

    /// Atomically installs a fully bound, explicitly trusted extension set.
    /// Failed validation preserves existing handlers. No entrypoint is executed.
    pub fn set_extensions(
        &mut self,
        extensions: crate::ExtensionRuntime,
    ) -> Result<(), crate::ExtensionError> {
        extensions.validate_bindings()?;
        self.extensions = extensions;
        Ok(())
    }

    pub fn take_extension_diagnostics(&mut self) -> Vec<crate::ExtensionDiagnostic> {
        self.extensions.take_diagnostics()
    }

    #[must_use]
    pub fn extension_tool_names(&self) -> Vec<&str> {
        self.extensions.tool_names()
    }

    fn with_extension_events<R>(
        &mut self,
        context: &RunContext,
        sink: &mut dyn FnMut(AgentEvent),
        action: impl FnOnce(&mut Self, &mut dyn FnMut(AgentEvent)) -> R,
    ) -> R {
        let mut hooks = std::mem::take(&mut self.extensions.hooks);
        let result = action(self, &mut |event| {
            hooks.dispatch(&event, context);
            sink(event);
        });
        self.extensions.hooks = hooks;
        result
    }

    /// Hosts scheduling turns externally call this once, only after their queue
    /// has become idle. Observers and the host sink receive the same event.
    pub fn notify_settled(&mut self, context: &RunContext, sink: &mut dyn FnMut(AgentEvent)) {
        self.with_extension_events(context, sink, |_runtime, sink| {
            sink(AgentEvent::AgentSettled);
        });
    }

    #[must_use]
    pub fn with_max_iterations(mut self, max_iterations: usize) -> Self {
        self.max_iterations = max_iterations;
        self
    }

    #[must_use]
    pub fn with_auto_compaction_input_tokens_threshold(mut self, threshold: u32) -> Self {
        self.auto_compaction_input_tokens_threshold = threshold;
        self
    }

    /// 设置模型上下文窗口（token）。大于 0 时，每次模型调用前会按真实窗口
    /// 估算占用并在接近上限时自动压缩（优先请求模型摘要），避免把整段历史
    /// 反复发给上游、或因宿主侧裁剪导致失忆与缓存永不命中。
    #[must_use]
    pub fn with_context_window(mut self, context_window: usize) -> Self {
        self.context_window = context_window;
        self
    }

    #[must_use]
    pub fn with_reserved_output_tokens(mut self, reserved_output_tokens: usize) -> Self {
        self.reserved_output_tokens = reserved_output_tokens;
        self
    }

    #[must_use]
    pub fn with_tool_definition_tokens(mut self, tool_definition_tokens: usize) -> Self {
        self.tool_definition_tokens = tool_definition_tokens;
        self
    }

    /// 注册增量树检查点回调：在每次完成完整工具迭代或上下文压缩后触发，
    /// 便于宿主在长任务中途原子持久化 `.tree.json`，防止崩溃丢失中间成果。
    #[must_use]
    pub fn with_tree_checkpoint(
        mut self,
        callback: impl FnMut(&crate::SessionTree) + 'static,
    ) -> Self {
        self.tree_checkpoint = Some(Box::new(callback));
        self
    }

    fn notify_tree_checkpoint(&mut self) {
        if let Some(mut callback) = self.tree_checkpoint.take() {
            callback(&self.session_tree);
            self.tree_checkpoint = Some(callback);
        }
    }

    /// Runs one input and then consumes queued steering/follow-up inputs after
    /// each turn ends, emitting `AgentSettled` only once the batch finishes.
    /// The permission prompter applies to the initial turn; queued turns use the
    /// configured non-interactive policy. Hosts can use `RunQueue::interrupt`
    /// between turns to discard late work. On error, pending work is left with
    /// the caller and no settled event is emitted: the host must resume or
    /// discard that work before declaring the batch settled.
    pub fn run_turn_with_queue(
        &mut self,
        user_input: impl Into<String>,
        prompter: Option<&mut dyn PermissionPrompter>,
        queue: &mut crate::RunQueue,
        context: &RunContext,
        sink: &mut dyn FnMut(AgentEvent),
    ) -> Result<Vec<TurnSummary>, RuntimeError> {
        let input = user_input.into();
        self.with_extension_events(context, sink, |runtime, sink| {
            runtime.run_queue_inner(input, prompter, queue, context, sink)
        })
    }

    fn run_queue_inner(
        &mut self,
        user_input: String,
        mut prompter: Option<&mut dyn PermissionPrompter>,
        queue: &mut crate::RunQueue,
        context: &RunContext,
        sink: &mut dyn FnMut(AgentEvent),
    ) -> Result<Vec<TurnSummary>, RuntimeError> {
        let mut summaries = Vec::new();
        let mut input = user_input;
        loop {
            let result = self.run_turn_once(input, prompter.take(), context, sink, &mut || None);
            summaries.push(result?);
            let Some(next) = queue.drain_next() else {
                break;
            };
            input = next.into_input();
        }
        sink(AgentEvent::AgentSettled);
        Ok(summaries)
    }

    pub fn run_turn(
        &mut self,
        user_input: impl Into<String>,
        prompter: Option<&mut dyn PermissionPrompter>,
    ) -> Result<TurnSummary, RuntimeError> {
        let mut sink = |_event: AgentEvent| {};
        self.run_turn_with_events(user_input, prompter, &mut sink)
    }

    /// Runs a turn while emitting provider-independent lifecycle events.
    pub fn run_turn_with_events(
        &mut self,
        user_input: impl Into<String>,
        prompter: Option<&mut dyn PermissionPrompter>,
        sink: &mut dyn FnMut(AgentEvent),
    ) -> Result<TurnSummary, RuntimeError> {
        self.run_turn_with_context_events(user_input, prompter, &RunContext::detached(), sink)
    }

    /// Runs a turn with host-provided identity, working directory and
    /// cooperative cancellation/deadline state.
    pub fn run_turn_with_context_events(
        &mut self,
        user_input: impl Into<String>,
        prompter: Option<&mut dyn PermissionPrompter>,
        context: &RunContext,
        sink: &mut dyn FnMut(AgentEvent),
    ) -> Result<TurnSummary, RuntimeError> {
        let result = self.run_turn_in_batch(user_input, prompter, context, sink);
        self.notify_settled(context, sink);
        result
    }

    /// Executes one turn without declaring the host's queue settled. Hosts must
    /// call `notify_settled` after consuming or discarding their pending work.
    pub fn run_turn_in_batch(
        &mut self,
        user_input: impl Into<String>,
        prompter: Option<&mut dyn PermissionPrompter>,
        context: &RunContext,
        sink: &mut dyn FnMut(AgentEvent),
    ) -> Result<TurnSummary, RuntimeError> {
        self.run_turn_in_batch_with_steering(user_input, prompter, context, sink, &mut || None)
    }

    /// Opt-in steering at a complete assistant/tool iteration boundary, after
    /// automatic verification and before the next model call (or completion).
    /// Polls at most one input per iteration, never before the first model call,
    /// after observed cancellation, or without remaining model-call budget. The callback
    /// must be nonblocking and must not dequeue follow-ups. Returning `Some`
    /// transfers ownership: the input is immediately recorded as a canonical
    /// user message, even if cancellation or provider failure follows.
    ///
    /// This is still one Runtime turn, not a separate lifecycle per injected
    /// input. Hosts own request correlation, final responses, persistence and
    /// settlement; polling is not an execution or durability acknowledgment.
    pub fn run_turn_in_batch_with_steering(
        &mut self,
        user_input: impl Into<String>,
        prompter: Option<&mut dyn PermissionPrompter>,
        context: &RunContext,
        sink: &mut dyn FnMut(AgentEvent),
        steering: &mut dyn FnMut() -> Option<String>,
    ) -> Result<TurnSummary, RuntimeError> {
        let input = user_input.into();
        self.with_extension_events(context, sink, |runtime, sink| {
            runtime.run_turn_once(input, prompter, context, sink, steering)
        })
    }

    fn run_turn_once(
        &mut self,
        user_input: String,
        prompter: Option<&mut dyn PermissionPrompter>,
        context: &RunContext,
        sink: &mut dyn FnMut(AgentEvent),
        steering: &mut dyn FnMut() -> Option<String>,
    ) -> Result<TurnSummary, RuntimeError> {
        let result = self.run_turn_inner(user_input, prompter, context, sink, steering);
        // Balance AgentStart on both success and error. Settlement belongs to
        // the caller, which knows whether more queued work remains.
        sink(AgentEvent::AgentEnd);
        result
    }

    #[allow(clippy::too_many_lines)]
    fn run_turn_inner(
        &mut self,
        user_input: String,
        mut prompter: Option<&mut dyn PermissionPrompter>,
        context: &RunContext,
        sink: &mut dyn FnMut(AgentEvent),
        steering: &mut dyn FnMut() -> Option<String>,
    ) -> Result<TurnSummary, RuntimeError> {
        sink(AgentEvent::AgentStart);
        sink(AgentEvent::TurnStart);
        if !context.is_cancelled() {
            let prompt_hook = self.hook_runner.run_user_prompt_submit(&user_input);
            if prompt_hook.is_denied() {
                let reason = if prompt_hook.messages().is_empty() {
                    "UserPromptSubmit hook denied prompt".to_string()
                } else {
                    prompt_hook.messages().join("; ")
                };
                let error = RuntimeError::new(reason);
                sink(AgentEvent::AgentError(error.to_string()));
                return Err(error);
            }
        }
        self.append_message(ConversationMessage::user_text(user_input));

        let mut assistant_messages = Vec::new();
        let mut tool_results = Vec::new();
        let mut iterations = 0;
        let mut verification_attempts = 0;
        let mut in_loop_removed = 0usize;
        let mut overflow_recovery_attempts = 0usize;
        let failure_breaker_threshold: usize = 3;
        let mut recent_tool_calls: std::collections::VecDeque<u64> =
            std::collections::VecDeque::with_capacity(16);
        let mut consecutive_failures: Option<(u64, usize)> = None;

        loop {
            if context.is_cancelled() {
                let error = RuntimeError::new("agent run cancelled or deadline exceeded");
                sink(AgentEvent::AgentError(error.to_string()));
                return Err(error);
            }
            iterations += 1;
            if iterations > self.max_iterations {
                let error = RuntimeError::new(
                    "conversation loop exceeded the maximum number of iterations",
                );
                sink(AgentEvent::AgentError(error.to_string()));
                return Err(error);
            }

            // 每次模型调用前按真实窗口估算占用，接近上限时先压缩，
            // 避免把膨胀的历史整段发给上游。
            in_loop_removed += self.maybe_compact_in_loop(context, sink);

            let request = ApiRequest {
                system_prompt: self.system_prompt.clone(),
                messages: self.session.messages.clone(),
            };
            let events =
                match self
                    .api_client
                    .stream_with_text_events(request, context, &mut |text| {
                        if !text.is_empty() {
                            sink(AgentEvent::TextDelta(text.to_owned()));
                        }
                    }) {
                    Ok(events) => events,
                    Err(error) => {
                        let message = error.to_string();
                        if !context.is_cancelled()
                            && overflow_recovery_attempts < 2
                            && is_context_overflow_error(&message)
                        {
                            overflow_recovery_attempts += 1;
                            if let Some(limit) = extract_reported_context_limit(&message) {
                                if self.context_window == 0 || limit < self.context_window {
                                    self.context_window = limit;
                                }
                            }
                            let recovered = self.recover_from_overflow(
                                overflow_recovery_attempts,
                                context,
                                sink,
                            );
                            if recovered.0 > 0 || recovered.1 {
                                in_loop_removed += recovered.0;
                                continue;
                            }
                        }
                        sink(AgentEvent::AgentError(message));
                        return Err(error);
                    }
                };
            let (assistant_message, usage) = match build_assistant_message(events) {
                Ok(value) => value,
                Err(error) => {
                    sink(AgentEvent::AgentError(error.to_string()));
                    return Err(error);
                }
            };
            for block in &assistant_message.blocks {
                if let ContentBlock::ToolUse { id, name, input } = block {
                    sink(AgentEvent::ToolCallStart {
                        id: id.clone(),
                        name: name.clone(),
                        input: input.clone(),
                    });
                }
            }
            if let Some(usage) = usage {
                self.usage_tracker.record(usage);
            }
            let pending_tool_uses = assistant_message
                .blocks
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::ToolUse { id, name, input } => {
                        Some((id.clone(), name.clone(), input.clone()))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();

            self.append_message(assistant_message.clone());
            assistant_messages.push(assistant_message);

            let has_tool_uses = !pending_tool_uses.is_empty();

            let mut mutated_this_iteration = false;
            let mut errored_this_iteration = false;
            let mut tool_cursor = 0usize;
            while tool_cursor < pending_tool_uses.len() {
                // 检查从 tool_cursor 开始是否有一组连续的只读工具（≥2个）可并发执行：
                // 仅对无需交互弹窗即可放行的只读工具做无副作用预检，避免重复触发权限提示或 PreToolUse Hook。
                if self.tool_executor.supports_parallel_read_only()
                    && !context.is_cancelled()
                    && pending_tool_uses.len() - tool_cursor >= 2
                    && is_parallel_read_only_tool(&pending_tool_uses[tool_cursor].1)
                    && !self
                        .extensions
                        .owns_namespace(&pending_tool_uses[tool_cursor].1)
                {
                    let mut batch_end = tool_cursor;
                    let mut simulated_window = recent_tool_calls.clone();
                    let mut batch_prior_repeats = Vec::new();
                    while batch_end < pending_tool_uses.len() {
                        let (_, ref tname, ref tinput) = pending_tool_uses[batch_end];
                        if !is_parallel_read_only_tool(tname)
                            || self.extensions.owns_namespace(tname)
                        {
                            break;
                        }
                        let fp = tool_call_fingerprint(tname, tinput);
                        let repeats = simulated_window.iter().filter(|&&x| x == fp).count();
                        if repeats >= 4 {
                            break;
                        }
                        if !matches!(
                            self.permission_policy.authorize(tname, tinput, None),
                            PermissionOutcome::Allow
                        ) {
                            break;
                        }
                        if simulated_window.len() >= 16 {
                            simulated_window.pop_front();
                        }
                        simulated_window.push_back(fp);
                        batch_prior_repeats.push(repeats);
                        batch_end += 1;
                    }
                    if batch_end - tool_cursor >= 2 {
                        recent_tool_calls = simulated_window;
                        let mut pre_hooks = Vec::with_capacity(batch_end - tool_cursor);
                        let mut runnable_calls: Vec<(&str, &str)> = Vec::new();
                        for (_, tname, tinput) in &pending_tool_uses[tool_cursor..batch_end] {
                            let pre = if context.is_cancelled() {
                                HookRunResult::allow(Vec::new())
                            } else {
                                self.hook_runner.run_pre_tool_use(tname, tinput)
                            };
                            if !pre.is_denied() {
                                runnable_calls.push((tname.as_str(), tinput.as_str()));
                            }
                            pre_hooks.push(pre);
                        }
                        let mut exec_results = if runnable_calls.is_empty() {
                            Vec::new()
                        } else {
                            self.tool_executor
                                .execute_read_only_batch(&runnable_calls, context)
                        }
                        .into_iter();
                        for (offset, pre_hook_result) in pre_hooks.iter().enumerate() {
                            let (tool_use_id, tool_name, input) =
                                pending_tool_uses[tool_cursor + offset].clone();
                            let prior_repeats = batch_prior_repeats[offset];
                            let (result_message, diagnostics) = if pre_hook_result.is_denied() {
                                let deny_message =
                                    format!("PreToolUse hook denied tool `{tool_name}`");
                                (
                                    ConversationMessage::tool_result(
                                        tool_use_id.clone(),
                                        tool_name,
                                        format_hook_message(pre_hook_result, &deny_message),
                                        true,
                                    ),
                                    ToolDiagnostics::default(),
                                )
                            } else {
                                let mut tool_result = exec_results
                                    .next()
                                    .unwrap_or_else(|| ToolResult::error("missing batch result"));
                                if tool_result.timed_out {
                                    tool_result.output.push_str("\nThis call timed out. Continue independent tasks. Before retrying this task, check for partial results and narrow its scope.");
                                }
                                let diagnostics = ToolDiagnostics {
                                    stdout: tool_result.stdout.clone(),
                                    stderr: tool_result.stderr.clone(),
                                    exit_code: tool_result.exit_code,
                                    content_blocks: tool_result.content_blocks.clone(),
                                    duration_ms: tool_result.duration_ms,
                                    cancelled: tool_result.cancelled,
                                    timed_out: tool_result.timed_out,
                                };
                                let mut output = merge_hook_feedback(
                                    pre_hook_result.messages(),
                                    tool_result.output,
                                    false,
                                );
                                let mut is_error = tool_result.is_error;
                                let post_hook_result = if context.is_cancelled() {
                                    HookRunResult::allow(Vec::new())
                                } else {
                                    self.hook_runner
                                        .run_post_tool_use(&tool_name, &input, &output, is_error)
                                };
                                if post_hook_result.is_denied() {
                                    is_error = true;
                                }
                                output = merge_hook_feedback(
                                    post_hook_result.messages(),
                                    output,
                                    post_hook_result.is_denied(),
                                );
                                if prior_repeats >= 2 {
                                    use std::fmt::Write as _;
                                    let _ = write!(
                                        output,
                                        "\n\n[Doom-Loop Warning] You have called `{tool_name}` with identical arguments {} times recently. Check whether you are stuck and try a different strategy.",
                                        prior_repeats + 1
                                    );
                                }
                                (
                                    ConversationMessage::tool_result(
                                        tool_use_id.clone(),
                                        tool_name,
                                        output,
                                        is_error,
                                    ),
                                    diagnostics,
                                )
                            };
                            if let Some(ContentBlock::ToolResult {
                                output, is_error, ..
                            }) = result_message.blocks.first()
                            {
                                sink(AgentEvent::ToolCallEnd {
                                    id: tool_use_id,
                                    output: output.clone(),
                                    stdout: diagnostics.stdout,
                                    stderr: diagnostics.stderr,
                                    exit_code: diagnostics.exit_code,
                                    content_blocks: diagnostics.content_blocks,
                                    is_error: *is_error,
                                    duration_ms: diagnostics.duration_ms,
                                    cancelled: diagnostics.cancelled,
                                    timed_out: diagnostics.timed_out,
                                });
                            }
                            if matches!(
                                result_message.blocks.first(),
                                Some(ContentBlock::ToolResult { is_error: true, .. })
                            ) {
                                errored_this_iteration = true;
                            }
                            self.append_message(result_message.clone());
                            tool_results.push(result_message);
                        }
                        tool_cursor = batch_end;
                        continue;
                    }
                }

                let (tool_use_id, tool_name, input) = pending_tool_uses[tool_cursor].clone();
                tool_cursor += 1;
                if context.is_cancelled() {
                    // Complete every recorded tool_use before the next queued
                    // turn. Never execute skipped calls or leave an invalid
                    // provider conversation with missing tool_result blocks.
                    let output = "Tool execution skipped: run interrupted".to_string();
                    sink(AgentEvent::ToolCallEnd {
                        id: tool_use_id.clone(),
                        output: output.clone(),
                        stdout: String::new(),
                        stderr: String::new(),
                        exit_code: None,
                        content_blocks: Vec::new(),
                        is_error: true,
                        duration_ms: 0,
                        cancelled: !context.is_timed_out(),
                        timed_out: context.is_timed_out(),
                    });
                    let result =
                        ConversationMessage::tool_result(tool_use_id, tool_name, output, true);
                    self.append_message(result.clone());
                    tool_results.push(result);
                    errored_this_iteration = true;
                    continue;
                }
                let extension_tool = self.extensions.owns_namespace(&tool_name);
                let tool_is_mutating =
                    MUTATING_TOOLS.contains(&tool_name.as_str()) || extension_tool;
                let call_fingerprint = tool_call_fingerprint(&tool_name, &input);
                let prior_repeats = recent_tool_calls
                    .iter()
                    .filter(|&&fp| fp == call_fingerprint)
                    .count();
                if recent_tool_calls.len() >= 16 {
                    recent_tool_calls.pop_front();
                }
                recent_tool_calls.push_back(call_fingerprint);

                let failure_breaker_count = consecutive_failures
                    .filter(|(fp, count)| {
                        *fp == call_fingerprint && *count >= failure_breaker_threshold
                    })
                    .map(|(_, count)| count);

                let (result_message, diagnostics) = if let Some(fail_count) = failure_breaker_count
                {
                    (
                        ConversationMessage::tool_result(
                            tool_use_id.clone(),
                            tool_name,
                            format!(
                                "[Failure Circuit Breaker] Blocked repeated identical failing tool call ({fail_count} consecutive failures). Fix the root cause or switch strategy before retrying."
                            ),
                            true,
                        ),
                        ToolDiagnostics::default(),
                    )
                } else if prior_repeats >= 4 {
                    (
                        ConversationMessage::tool_result(
                            tool_use_id.clone(),
                            tool_name,
                            format!(
                                "[Doom-Loop Guard] Blocked repeated identical tool call ({} times in recent steps). Change your approach, inspect the root cause, or ask the user instead of repeating the same call.",
                                prior_repeats + 1
                            ),
                            true,
                        ),
                        ToolDiagnostics::default(),
                    )
                } else {
                    let permission_outcome = if let Some(prompt) = prompter.as_mut() {
                        self.permission_policy
                            .authorize(&tool_name, &input, Some(*prompt))
                    } else {
                        self.permission_policy.authorize(&tool_name, &input, None)
                    };

                    match permission_outcome {
                        PermissionOutcome::Allow => {
                            let pre_hook_result = if context.is_cancelled() {
                                HookRunResult::allow(Vec::new())
                            } else {
                                self.hook_runner.run_pre_tool_use(&tool_name, &input)
                            };
                            if pre_hook_result.is_denied() {
                                let deny_message =
                                    format!("PreToolUse hook denied tool `{tool_name}`");
                                (
                                    ConversationMessage::tool_result(
                                        tool_use_id.clone(),
                                        tool_name,
                                        format_hook_message(&pre_hook_result, &deny_message),
                                        true,
                                    ),
                                    ToolDiagnostics::default(),
                                )
                            } else {
                                let mut tool_result = if extension_tool {
                                    self.extensions
                                        .execute_result_with_context(&tool_name, &input, context)
                                } else {
                                    self.tool_executor
                                        .execute_result_with_context(&tool_name, &input, context)
                                };
                                if tool_result.timed_out
                                    && !extension_tool
                                    && matches!(
                                        tool_name.as_str(),
                                        "read_file" | "glob_search" | "grep_search"
                                    )
                                    && !context.is_cancelled()
                                {
                                    sleep_cancellable(
                                        std::time::Duration::from_millis(500),
                                        context,
                                    );
                                    if !context.is_cancelled() {
                                        tool_result =
                                            self.tool_executor.execute_result_with_context(
                                                &tool_name, &input, context,
                                            );
                                    }
                                }
                                if tool_result.timed_out {
                                    tool_result.output.push_str("\nThis call timed out. Continue independent tasks. Before retrying this task, check for partial results and narrow its scope.");
                                }
                                let diagnostics = ToolDiagnostics {
                                    stdout: tool_result.stdout.clone(),
                                    stderr: tool_result.stderr.clone(),
                                    exit_code: tool_result.exit_code,
                                    content_blocks: tool_result.content_blocks.clone(),
                                    duration_ms: tool_result.duration_ms,
                                    cancelled: tool_result.cancelled,
                                    timed_out: tool_result.timed_out,
                                };
                                let mut output = tool_result.output;
                                let mut is_error = tool_result.is_error;
                                output =
                                    merge_hook_feedback(pre_hook_result.messages(), output, false);

                                let post_hook_result = if context.is_cancelled() {
                                    HookRunResult::allow(Vec::new())
                                } else {
                                    self.hook_runner
                                        .run_post_tool_use(&tool_name, &input, &output, is_error)
                                };
                                if post_hook_result.is_denied() {
                                    is_error = true;
                                }
                                output = merge_hook_feedback(
                                    post_hook_result.messages(),
                                    output,
                                    post_hook_result.is_denied(),
                                );
                                if prior_repeats >= 2 {
                                    use std::fmt::Write as _;
                                    let _ = write!(
                                        output,
                                        "\n\n[Doom-Loop Warning] You have called `{tool_name}` with identical arguments {} times recently. Check whether you are stuck and try a different strategy.",
                                        prior_repeats + 1
                                    );
                                }

                                (
                                    ConversationMessage::tool_result(
                                        tool_use_id.clone(),
                                        tool_name,
                                        output,
                                        is_error,
                                    ),
                                    diagnostics,
                                )
                            }
                        }
                        PermissionOutcome::Deny { reason } => (
                            ConversationMessage::tool_result(
                                tool_use_id.clone(),
                                tool_name,
                                reason,
                                true,
                            ),
                            ToolDiagnostics::default(),
                        ),
                    }
                };
                if let Some(ContentBlock::ToolResult {
                    output, is_error, ..
                }) = result_message.blocks.first()
                {
                    sink(AgentEvent::ToolCallEnd {
                        id: tool_use_id.clone(),
                        output: output.clone(),
                        stdout: diagnostics.stdout.clone(),
                        stderr: diagnostics.stderr.clone(),
                        exit_code: diagnostics.exit_code,
                        content_blocks: diagnostics.content_blocks.clone(),
                        is_error: *is_error,
                        duration_ms: diagnostics.duration_ms,
                        cancelled: diagnostics.cancelled,
                        timed_out: diagnostics.timed_out,
                    });
                }
                let result_is_error = matches!(
                    result_message.blocks.first(),
                    Some(ContentBlock::ToolResult { is_error: true, .. })
                );
                if result_is_error {
                    errored_this_iteration = true;
                    consecutive_failures = match consecutive_failures {
                        Some((fp, count)) if fp == call_fingerprint => {
                            Some((fp, count.saturating_add(1)))
                        }
                        _ => Some((call_fingerprint, 1)),
                    };
                } else {
                    consecutive_failures = None;
                    if tool_is_mutating {
                        mutated_this_iteration = true;
                    }
                }
                self.append_message(result_message.clone());
                tool_results.push(result_message);
            }

            if has_tool_uses {
                self.notify_tree_checkpoint();
            }

            if mutated_this_iteration && !errored_this_iteration {
                if let Some(command) = self.verification_command.clone() {
                    if verification_attempts < self.verification_max_retries {
                        verification_attempts += 1;
                        sink(AgentEvent::VerificationStart {
                            command: command.clone(),
                        });
                        let verification_failure = run_verification_command(&command, context);
                        let verification_output = verification_failure
                            .clone()
                            .unwrap_or_else(|| "Automatic verification passed.".to_string());
                        let verification_success = verification_failure.is_none();
                        if let Some(failure) = verification_failure {
                            self.append_message(ConversationMessage::user_text(failure));
                        }
                        sink(AgentEvent::VerificationEnd {
                            command,
                            success: verification_success,
                            output: verification_output,
                        });
                    }
                }
            }

            let mut steered = false;
            if iterations < self.max_iterations && !context.is_cancelled() {
                if let Some(input) = steering() {
                    // Once transferred, record even if cancellation raced the
                    // callback. Unconsumed inputs remain owned by the caller.
                    self.append_message(ConversationMessage::user_text(input));
                    steered = true;
                }
            }
            if !has_tool_uses && !steered {
                break;
            }
        }

        sink(AgentEvent::CompactionStart);
        let end_of_turn = self.maybe_auto_compact();
        if let Some(compaction) = &end_of_turn {
            sink(AgentEvent::CompactionEnd {
                removed_message_count: compaction.removed_message_count,
            });
        }
        if !context.is_cancelled() {
            let _ = self.hook_runner.run_stop("end_turn");
        }
        sink(AgentEvent::TurnEnd);

        // 循环内压缩与轮末阈值压缩的移除数合并上报。
        let total_removed =
            in_loop_removed + end_of_turn.map_or(0, |compaction| compaction.removed_message_count);
        let auto_compaction = (total_removed > 0).then_some(AutoCompactionEvent {
            removed_message_count: total_removed,
        });

        Ok(TurnSummary {
            assistant_messages,
            tool_results,
            iterations,
            usage: self.usage_tracker.cumulative_usage(),
            auto_compaction,
        })
    }

    #[must_use]
    pub fn compact(&self, config: CompactionConfig) -> CompactionResult {
        compact_session(&self.session, config)
    }

    /// Applies compaction without discarding the pre-compaction tree history.
    /// The existing `compact` method remains a non-mutating preview.
    pub fn apply_compaction(&mut self, config: CompactionConfig) -> CompactionResult {
        let result = self.compact_with_best_summary(config, &RunContext::detached());
        if result.removed_message_count > 0 {
            self.session_tree
                .append_compaction(&result.compacted_session, result.removed_message_count);
            self.session = result.compacted_session.clone();
            self.notify_tree_checkpoint();
        }
        result
    }

    #[must_use]
    pub fn session_tree(&self) -> &crate::SessionTree {
        &self.session_tree
    }

    /// Atomically selects a durable tree. Provider, permissions, tools, hooks,
    /// and extensions remain host-configured; model markers are metadata only.
    pub fn resume_session_tree(
        &mut self,
        tree: crate::SessionTree,
    ) -> Result<(), crate::SessionError> {
        let session = tree.restore_session()?;
        validate_branch_context(&session)?;
        self.usage_tracker = UsageTracker::from_session(&session);
        self.session = session;
        self.session_tree = tree;
        Ok(())
    }

    /// Selects a branch point without deleting either the old or new history.
    /// Incomplete tool exchanges cannot become model contexts.
    pub fn fork_session_tree(&mut self, entry_id: &str) -> Result<(), crate::SessionError> {
        let mut tree = self.session_tree.clone();
        tree.fork(entry_id)
            .ok_or_else(|| crate::SessionError::Format("unknown branch entry".to_string()))?;
        self.resume_session_tree(tree)
    }

    /// Replaces only the active message projection, retaining prior entries,
    /// archive, metadata and host configuration. Edits, deletions and truncation
    /// are recorded as a typed splice, never by rebuilding a linear-only tree.
    /// Returns the revision entry id, or `None` for an unchanged projection.
    pub fn replace_active_messages(
        &mut self,
        messages: Vec<ConversationMessage>,
    ) -> Result<Option<String>, crate::SessionError> {
        let mut session = self.session.clone();
        session.messages = messages;
        validate_branch_context(&session)?;
        let usage = UsageTracker::from_session(&session);
        let id = self
            .session_tree
            .append_context_revision(&self.session.messages, &session.messages);
        if id.is_some() {
            self.session = session;
            self.usage_tracker = usage;
        }
        Ok(id)
    }

    /// Records a host-selected model, but does not reconfigure the provider.
    pub fn record_model_change(&mut self, model: impl Into<String>) -> String {
        self.session_tree.record_model_change(model)
    }

    /// Adds a real system message to the active context and durable history.
    pub fn append_system_event(&mut self, content: impl Into<String>) -> String {
        let message = ConversationMessage {
            role: MessageRole::System,
            blocks: vec![ContentBlock::Text {
                text: content.into(),
            }],
            usage: None,
        };
        let id = self.session_tree.append_message(&message);
        self.session.messages.push(message);
        id
    }

    /// Tree-first persistence; the linear JSON is a compatibility export, not
    /// an independently writable source once a durable tree exists.
    pub fn save_session_state(
        &mut self,
        project_root: &std::path::Path,
        id: &str,
    ) -> Result<(), crate::SessionError> {
        let mut tree = self.session_tree.clone();
        let session = crate::session_store::save_session_state(project_root, id, &mut tree)?;
        self.session_tree = tree;
        self.session = session;
        Ok(())
    }

    /// Saves an explicitly selected external session file and its tree sidecar.
    pub fn save_session_state_to_path(
        &mut self,
        path: &std::path::Path,
    ) -> Result<(), crate::SessionError> {
        let mut tree = self.session_tree.clone();
        let session = crate::save_session_state_to_path(path, &mut tree)?;
        self.session_tree = tree;
        self.session = session;
        Ok(())
    }

    fn append_message(&mut self, message: ConversationMessage) {
        let id = self.session_tree.append_message(&message);
        if message.role == MessageRole::Assistant {
            if let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
                self.session_tree
                    .reply_times
                    .insert(id.clone(), now.as_secs().cast_signed());
            }
            let thinking = self.api_client.take_display_thinking();
            if !thinking.is_empty() {
                self.session_tree.display_thinking.insert(id, thinking);
            }
        }
        self.session.messages.push(message);
    }

    #[must_use]
    pub fn estimated_tokens(&self) -> usize {
        estimate_session_tokens(&self.session)
    }

    #[must_use]
    pub fn usage(&self) -> &UsageTracker {
        &self.usage_tracker
    }

    #[must_use]
    pub fn session(&self) -> &Session {
        &self.session
    }

    #[must_use]
    pub fn into_session(self) -> Session {
        self.session
    }

    fn maybe_auto_compact(&mut self) -> Option<AutoCompactionEvent> {
        let current_context = self.usage_tracker.current_turn_usage().context_tokens();
        if current_context < self.auto_compaction_input_tokens_threshold {
            return None;
        }

        let result = self.apply_compaction(CompactionConfig {
            max_estimated_tokens: 0,
            ..CompactionConfig::default()
        });

        if result.removed_message_count == 0 {
            return None;
        }

        Some(AutoCompactionEvent {
            removed_message_count: result.removed_message_count,
        })
    }

    /// 循环内自动压缩：仅当设置了真实上下文窗口时启用。每次模型调用前估算
    /// 系统提示 + 会话 + 工具定义 + 输出预留 + 余量的总占用，超过窗口 85% 时
    /// 压缩早期历史。返回本次移除的消息数。
    fn maybe_compact_in_loop(
        &mut self,
        context: &RunContext,
        sink: &mut dyn FnMut(AgentEvent),
    ) -> usize {
        const DEFAULT_TOOL_DEFINITION_RESERVE: usize = 4_000;
        const SAFETY_MARGIN: usize = 1_000;
        if self.context_window == 0 || context.is_cancelled() {
            return 0;
        }
        let window = self.context_window;
        let system_tokens = self
            .system_prompt
            .iter()
            .map(|section| estimate_text_tokens(section))
            .sum::<usize>();
        let session_tokens = estimate_session_tokens(&self.session);
        let tool_reserve = if self.tool_definition_tokens > 0 {
            self.tool_definition_tokens
        } else {
            DEFAULT_TOOL_DEFINITION_RESERVE
        };
        let output_reserve = if self.reserved_output_tokens > 0 {
            self.reserved_output_tokens.min(window / 2)
        } else {
            (window / 4).min(8_192)
        };
        let required = system_tokens
            .saturating_add(session_tokens)
            .saturating_add(tool_reserve)
            .saturating_add(output_reserve)
            .saturating_add(SAFETY_MARGIN);
        if required <= window.saturating_mul(85) / 100 {
            return 0;
        }

        sink(AgentEvent::CompactionStart);
        let config = CompactionConfig {
            preserve_recent_tokens: (window.saturating_mul(40) / 100).min(20_000),
            max_estimated_tokens: 0,
            ..CompactionConfig::default()
        };
        let result = self.compact_with_best_summary(config, context);
        let removed = result.removed_message_count;
        if removed > 0 {
            self.session_tree
                .append_compaction(&result.compacted_session, removed);
            self.session = result.compacted_session;
            self.notify_tree_checkpoint();
        }
        sink(AgentEvent::CompactionEnd {
            removed_message_count: removed,
        });
        removed
    }

    /// 上游返回上下文超窗错误后的反应式恢复：优先收紧保留预算压缩早期历史；
    /// 若无法移除消息（如单条超大工具输出），则截断过长工具输出以保证向前推进。
    fn recover_from_overflow(
        &mut self,
        attempt: usize,
        context: &RunContext,
        sink: &mut dyn FnMut(AgentEvent),
    ) -> (usize, bool) {
        let before_tokens = estimate_session_tokens(&self.session);
        sink(AgentEvent::CompactionStart);
        let preserve_messages = if attempt == 1 { 2 } else { 1 };
        let preserve_tokens = if self.context_window > 0 {
            (self.context_window / 4).clamp(2_000, 12_000)
        } else {
            6_000
        };
        let config = CompactionConfig {
            preserve_recent_messages: preserve_messages,
            preserve_recent_tokens: preserve_tokens,
            max_estimated_tokens: 0,
        };
        let result = self.compact_with_best_summary(config, context);
        let mut removed = result.removed_message_count;
        if removed > 0 {
            self.session_tree
                .append_compaction(&result.compacted_session, removed);
            self.session = result.compacted_session;
            self.notify_tree_checkpoint();
        }
        let mut shrunk = estimate_session_tokens(&self.session) < before_tokens;
        if removed == 0 || !shrunk {
            let max_tool_chars = if attempt == 1 { 4_000 } else { 1_500 };
            if truncate_oversized_tool_results(&mut self.session, max_tool_chars) > 0 {
                shrunk = estimate_session_tokens(&self.session) < before_tokens;
            }
            if removed == 0 && !shrunk && self.session.messages.len() > 1 {
                let fallback = compact_session(
                    &self.session,
                    CompactionConfig {
                        preserve_recent_messages: 1,
                        preserve_recent_tokens: 1_000,
                        max_estimated_tokens: 0,
                    },
                );
                if fallback.removed_message_count > 0 {
                    removed = fallback.removed_message_count;
                    self.session_tree
                        .append_compaction(&fallback.compacted_session, removed);
                    self.session = fallback.compacted_session;
                    shrunk = estimate_session_tokens(&self.session) < before_tokens;
                }
            }
        }
        sink(AgentEvent::CompactionEnd {
            removed_message_count: removed,
        });
        (removed, shrunk)
    }

    /// 优先请求模型生成摘要再压缩；失败或未启用窗口时回退到启发式摘要。
    fn compact_with_best_summary(
        &mut self,
        config: CompactionConfig,
        context: &RunContext,
    ) -> CompactionResult {
        if self.context_window > 0 {
            if let Some(summary) = self.llm_summary(config, context) {
                return compact_session_with_summary(&self.session, config, &summary);
            }
        }
        compact_session(&self.session, config)
    }

    /// 向模型请求一份压缩摘要。仅收集纯文本；出错、空响应或夹带工具调用都
    /// 视为不可用，返回 `None` 交由启发式兜底，绝不阻断主流程。
    fn llm_summary(&mut self, config: CompactionConfig, context: &RunContext) -> Option<String> {
        let (system_prompt, transcript) =
            build_summary_prompt_for_window(&self.session, config, self.context_window)?;
        let request = ApiRequest {
            system_prompt,
            messages: vec![ConversationMessage::user_text(transcript)],
        };
        let events = self.api_client.stream_summary(request, context).ok()?;
        let mut summary = String::new();
        for event in events {
            match event {
                AssistantEvent::TextDelta(text) => summary.push_str(&text),
                // 摘要只取纯文本；即便 provider 仍夹带工具调用也忽略，不阻断摘要。
                AssistantEvent::ToolUse { .. }
                | AssistantEvent::Usage(_)
                | AssistantEvent::MessageStop => {}
            }
        }
        let summary = summary.trim().to_string();
        if summary.is_empty() {
            None
        } else {
            Some(summary)
        }
    }
}

fn is_parallel_read_only_tool(tool_name: &str) -> bool {
    matches!(tool_name, "read_file" | "glob_search" | "grep_search")
}

fn tool_call_fingerprint(tool_name: &str, input: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    tool_name.hash(&mut hasher);
    input.trim().hash(&mut hasher);
    hasher.finish()
}

fn is_context_overflow_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    if lower.contains("too many tokens, please wait") || lower.contains("throttling") {
        return false;
    }
    [
        "context_length_exceeded",
        "context length exceeded",
        "maximum context length",
        "context limit exceeded",
        "exceeds the context limit",
        "prompt is too long",
        "input is too long",
        "too many tokens",
        "context window",
        "max_tokens_exceeded",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn extract_reported_context_limit(message: &str) -> Option<usize> {
    let lower = message.to_ascii_lowercase();
    for marker in [
        "context=",
        "maximum context length is ",
        "context limit (",
        "context window of ",
    ] {
        if let Some((_, tail)) = lower.split_once(marker) {
            let digits: String = tail
                .trim_start()
                .chars()
                .take_while(|ch| ch.is_ascii_digit() || *ch == ',')
                .filter(char::is_ascii_digit)
                .collect();
            if let Ok(value) = digits.parse::<usize>() {
                if (1_000..=100_000_000).contains(&value) {
                    return Some(value);
                }
            }
        }
    }
    None
}

pub(crate) fn validate_branch_context(session: &Session) -> Result<(), crate::SessionError> {
    let invalid = || {
        crate::SessionError::Format(
            "branch contains an incomplete or invalid tool exchange".to_string(),
        )
    };
    let mut pending = std::collections::BTreeMap::new();
    for message in &session.messages {
        if !pending.is_empty() && message.role != MessageRole::Tool {
            return Err(invalid());
        }
        let mut has_result = false;
        for block in &message.blocks {
            match block {
                ContentBlock::ToolUse { id, name, .. } => {
                    if message.role != MessageRole::Assistant
                        || pending.insert(id.as_str(), name.as_str()).is_some()
                    {
                        return Err(invalid());
                    }
                }
                ContentBlock::ToolResult {
                    tool_use_id,
                    tool_name,
                    ..
                } => {
                    if message.role != MessageRole::Tool
                        || pending.remove(tool_use_id.as_str()) != Some(tool_name.as_str())
                    {
                        return Err(invalid());
                    }
                    has_result = true;
                }
                ContentBlock::Text { .. } => {}
            }
        }
        if message.role == MessageRole::Tool && !has_result {
            return Err(invalid());
        }
    }
    if !pending.is_empty() {
        return Err(invalid());
    }
    Ok(())
}

#[must_use]
pub fn auto_compaction_threshold_from_env() -> u32 {
    parse_auto_compaction_threshold(
        std::env::var(AUTO_COMPACTION_THRESHOLD_ENV_VAR)
            .ok()
            .as_deref(),
    )
}

#[must_use]
fn parse_auto_compaction_threshold(value: Option<&str>) -> u32 {
    value
        .and_then(|raw| raw.trim().parse::<u32>().ok())
        .filter(|threshold| *threshold > 0)
        .unwrap_or(DEFAULT_AUTO_COMPACTION_INPUT_TOKENS_THRESHOLD)
}

fn verification_command_from_env() -> Option<String> {
    std::env::var(VERIFICATION_COMMAND_ENV_VAR)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[must_use]
fn verification_max_retries_from_env() -> usize {
    std::env::var(VERIFICATION_MAX_RETRIES_ENV_VAR)
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_VERIFICATION_MAX_RETRIES)
}

fn run_verification_command(command: &str, context: &RunContext) -> Option<String> {
    let input = BashCommandInput {
        command: command.to_string(),
        timeout: Some(VERIFICATION_TIMEOUT_MS),
        description: Some("Automatic verification after edits".to_string()),
        run_in_background: None,
        dangerously_disable_sandbox: None,
        namespace_restrictions: None,
        isolate_network: None,
        filesystem_mode: None,
        allowed_mounts: None,
    };

    match execute_bash_with_context(input, context) {
        Ok(output) => {
            if output.interrupted {
                return Some(format!(
                    "Automatic verification timed out or was interrupted.\n\nCommand: {command}"
                ));
            }
            let exit = output.return_code_interpretation?;
            let mut sections = vec![
                "Automatic verification failed after edits. Fix the problem before continuing."
                    .to_string(),
                String::new(),
                format!("Command: {command}"),
                format!("Exit: {exit}"),
            ];
            if !output.stdout.trim().is_empty() {
                sections.push(format!(
                    "stdout:\n{}",
                    truncate_verification_output(&output.stdout)
                ));
            }
            if !output.stderr.trim().is_empty() {
                sections.push(format!(
                    "stderr:\n{}",
                    truncate_verification_output(&output.stderr)
                ));
            }
            Some(sections.join("\n"))
        }
        Err(error) => Some(format!(
            "Automatic verification could not run: {error}\n\nCommand: {command}"
        )),
    }
}

fn truncate_verification_output(content: &str) -> String {
    let trimmed = content.trim();
    if trimmed.chars().count() <= MAX_VERIFICATION_OUTPUT_CHARS {
        return trimmed.to_string();
    }
    let mut truncated = trimmed
        .chars()
        .take(MAX_VERIFICATION_OUTPUT_CHARS)
        .collect::<String>();
    truncated.push_str("\n[truncated]");
    truncated
}

fn build_assistant_message(
    events: Vec<AssistantEvent>,
) -> Result<(ConversationMessage, Option<TokenUsage>), RuntimeError> {
    let mut text = String::new();
    let mut blocks = Vec::new();
    let mut finished = false;
    let mut usage = None;

    for event in events {
        match event {
            AssistantEvent::TextDelta(delta) => text.push_str(&delta),
            AssistantEvent::ToolUse { id, name, input } => {
                flush_text_block(&mut text, &mut blocks);
                blocks.push(ContentBlock::ToolUse { id, name, input });
            }
            AssistantEvent::Usage(value) => usage = Some(value),
            AssistantEvent::MessageStop => {
                finished = true;
            }
        }
    }

    flush_text_block(&mut text, &mut blocks);

    if !finished {
        return Err(RuntimeError::new(
            "assistant stream ended without a message stop event",
        ));
    }
    if blocks.is_empty() {
        return Err(RuntimeError::new("assistant stream produced no content"));
    }

    Ok((
        ConversationMessage::assistant_with_usage(blocks, usage),
        usage,
    ))
}

fn flush_text_block(text: &mut String, blocks: &mut Vec<ContentBlock>) {
    if !text.is_empty() {
        blocks.push(ContentBlock::Text {
            text: std::mem::take(text),
        });
    }
}

fn sleep_cancellable(duration: std::time::Duration, context: &RunContext) {
    const SLICE: std::time::Duration = std::time::Duration::from_millis(50);
    let deadline = std::time::Instant::now() + duration;
    while !context.is_cancelled() {
        let now = std::time::Instant::now();
        if now >= deadline {
            break;
        }
        std::thread::sleep((deadline - now).min(SLICE));
    }
}

fn format_hook_message(result: &HookRunResult, fallback: &str) -> String {
    if result.messages().is_empty() {
        fallback.to_string()
    } else {
        result.messages().join("\n")
    }
}

fn merge_hook_feedback(messages: &[String], output: String, denied: bool) -> String {
    if messages.is_empty() {
        return output;
    }

    let mut sections = Vec::new();
    if !output.trim().is_empty() {
        sections.push(output);
    }
    let label = if denied {
        "Hook feedback (denied)"
    } else {
        "Hook feedback"
    };
    sections.push(format!("{label}:\n{}", messages.join("\n")));
    sections.join("\n\n")
}

type ToolHandler = Box<dyn FnMut(&str) -> Result<String, ToolError>>;

#[derive(Default)]
pub struct StaticToolExecutor {
    handlers: BTreeMap<String, ToolHandler>,
}

impl StaticToolExecutor {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn register(
        mut self,
        tool_name: impl Into<String>,
        handler: impl FnMut(&str) -> Result<String, ToolError> + 'static,
    ) -> Self {
        self.handlers.insert(tool_name.into(), Box::new(handler));
        self
    }
}

impl ToolExecutor for StaticToolExecutor {
    fn execute(&mut self, tool_name: &str, input: &str) -> Result<String, ToolError> {
        self.handlers
            .get_mut(tool_name)
            .ok_or_else(|| ToolError::new(format!("unknown tool: {tool_name}")))?(input)
    }
}

#[cfg(test)]
#[allow(clippy::default_trait_access, clippy::single_char_pattern)]
mod tests {
    use super::{AgentEvent, RunContext};

    #[test]
    fn queued_turns_emit_one_settled_after_all_end_events() {
        struct Reply;
        impl ApiClient for Reply {
            fn stream(
                &mut self,
                _request: ApiRequest,
            ) -> Result<Vec<AssistantEvent>, RuntimeError> {
                Ok(vec![
                    AssistantEvent::TextDelta("reply".into()),
                    AssistantEvent::MessageStop,
                ])
            }
        }
        let mut runtime = ConversationRuntime::new(
            Session::new(),
            Reply,
            StaticToolExecutor::new(),
            PermissionPolicy::new(PermissionMode::ReadOnly),
            vec![],
        );
        let mut queue = crate::RunQueue::default();
        queue.enqueue_follow_up("later");
        queue.enqueue_steering("now");
        let mut events = Vec::new();
        let summaries = runtime
            .run_turn_with_queue(
                "root",
                None,
                &mut queue,
                &RunContext::detached(),
                &mut |event| events.push(event),
            )
            .expect("batch");
        assert_eq!(summaries.len(), 3);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, AgentEvent::AgentEnd))
                .count(),
            3
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, AgentEvent::AgentSettled))
                .count(),
            1
        );
        assert!(matches!(events.last(), Some(AgentEvent::AgentSettled)));
        let inputs: Vec<_> = runtime
            .session()
            .messages
            .iter()
            .filter(|m| m.role == MessageRole::User)
            .map(|m| m.blocks.clone())
            .collect();
        assert_eq!(
            inputs,
            [
                vec![ContentBlock::Text {
                    text: "root".into()
                }],
                vec![ContentBlock::Text { text: "now".into() }],
                vec![ContentBlock::Text {
                    text: "later".into()
                }]
            ]
        );
    }

    #[test]
    fn failed_queue_batch_leaves_settlement_to_the_host() {
        struct Fail;
        impl ApiClient for Fail {
            fn stream(
                &mut self,
                _request: ApiRequest,
            ) -> Result<Vec<AssistantEvent>, RuntimeError> {
                Err(RuntimeError::new("provider failed"))
            }
        }
        let mut runtime = ConversationRuntime::new(
            Session::new(),
            Fail,
            StaticToolExecutor::new(),
            PermissionPolicy::new(PermissionMode::ReadOnly),
            vec![],
        );
        let mut queue = crate::RunQueue::default();
        queue.enqueue_follow_up("later");
        let mut events = Vec::new();
        assert!(runtime
            .run_turn_with_queue(
                "root",
                None,
                &mut queue,
                &RunContext::detached(),
                &mut |event| events.push(event)
            )
            .is_err());
        assert!(!events.iter().any(|e| matches!(e, AgentEvent::AgentSettled)));
        assert!(
            !queue.is_empty(),
            "caller retains unexecuted work after error"
        );
    }

    #[test]
    fn cancellation_completes_skipped_tool_results_before_next_turn() {
        struct ToolsOnce(bool);
        impl ApiClient for ToolsOnce {
            fn stream(&mut self, request: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
                if !self.0 {
                    self.0 = true;
                    return Ok(vec![
                        AssistantEvent::ToolUse {
                            id: "first".into(),
                            name: "cancel".into(),
                            input: "{}".into(),
                        },
                        AssistantEvent::ToolUse {
                            id: "skipped".into(),
                            name: "never".into(),
                            input: "{}".into(),
                        },
                        AssistantEvent::MessageStop,
                    ]);
                }
                let result_ids: Vec<_> = request
                    .messages
                    .iter()
                    .flat_map(|m| &m.blocks)
                    .filter_map(|b| {
                        if let ContentBlock::ToolResult { tool_use_id, .. } = b {
                            Some(tool_use_id.as_str())
                        } else {
                            None
                        }
                    })
                    .collect();
                assert_eq!(result_ids, ["first", "skipped"]);
                Ok(vec![
                    AssistantEvent::TextDelta("recovered".into()),
                    AssistantEvent::MessageStop,
                ])
            }
        }
        let context = RunContext::detached();
        let token = context.clone();
        let executor = StaticToolExecutor::new()
            .register("cancel", move |_| {
                token.cancel();
                Ok("done".into())
            })
            .register("never", |_| {
                panic!("cancelled pending tool must not execute")
            });
        let mut runtime = ConversationRuntime::new(
            Session::new(),
            ToolsOnce(false),
            executor,
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec![],
        );
        let mut events = Vec::new();
        assert!(runtime
            .run_turn_with_context_events("root", None, &context, &mut |e| events.push(e))
            .is_err());
        assert!(events.iter().any(
            |e| matches!(e, AgentEvent::ToolCallEnd { id, cancelled: true, .. } if id == "skipped")
        ));
        runtime
            .run_turn_with_context_events("follow-up", None, &RunContext::detached(), &mut |_| {})
            .expect("valid conversation can continue");
    }

    #[test]
    fn run_context_exposes_identity_and_cooperative_cancellation() {
        let context = RunContext::new("session-1", "run-1", PathBuf::from("/tmp/project"));
        assert_eq!(context.session_id(), "session-1");
        assert_eq!(context.run_id(), "run-1");
        assert_eq!(context.cwd(), Path::new("/tmp/project"));
        assert!(!context.is_cancelled());
        context.cancel();
        assert!(context.is_cancelled());
    }

    #[test]
    fn agent_events_have_stable_terminal_semantics() {
        assert!(!AgentEvent::TurnStart.is_terminal());
        assert!(!AgentEvent::AgentEnd.is_terminal());
        assert!(AgentEvent::AgentSettled.is_terminal());
        assert!(AgentEvent::AgentError("failed".to_string()).is_terminal());
    }

    #[test]
    fn provider_events_map_to_common_agent_events() {
        assert_eq!(
            AgentEvent::from_assistant_event(AssistantEvent::TextDelta("hi".to_string())),
            Some(AgentEvent::TextDelta("hi".to_string()))
        );
        assert!(AgentEvent::from_assistant_event(AssistantEvent::MessageStop).is_none());
    }

    use super::{
        parse_auto_compaction_threshold, ApiClient, ApiRequest, AssistantEvent,
        AutoCompactionEvent, ConversationRuntime, RuntimeError, StaticToolExecutor,
        DEFAULT_AUTO_COMPACTION_INPUT_TOKENS_THRESHOLD,
    };
    use crate::compact::CompactionConfig;
    use crate::config::{RuntimeFeatureConfig, RuntimeHookConfig};
    use crate::permissions::{
        PermissionMode, PermissionPolicy, PermissionPromptDecision, PermissionPrompter,
        PermissionRequest,
    };
    use crate::prompt::{ProjectContext, SystemPromptBuilder};
    use crate::session::{ContentBlock, MessageRole, Session};
    use crate::usage::TokenUsage;
    use std::path::{Path, PathBuf};

    struct ScriptedApiClient {
        call_count: usize,
    }

    impl ApiClient for ScriptedApiClient {
        fn stream(&mut self, request: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
            self.call_count += 1;
            match self.call_count {
                1 => {
                    assert!(request
                        .messages
                        .iter()
                        .any(|message| message.role == MessageRole::User));
                    Ok(vec![
                        AssistantEvent::TextDelta("Let me calculate that.".to_string()),
                        AssistantEvent::ToolUse {
                            id: "tool-1".to_string(),
                            name: "add".to_string(),
                            input: "2,2".to_string(),
                        },
                        AssistantEvent::Usage(TokenUsage {
                            input_tokens: 20,
                            output_tokens: 6,
                            cache_creation_input_tokens: 1,
                            cache_read_input_tokens: 2,
                        }),
                        AssistantEvent::MessageStop,
                    ])
                }
                2 => {
                    let last_message = request
                        .messages
                        .last()
                        .expect("tool result should be present");
                    assert_eq!(last_message.role, MessageRole::Tool);
                    Ok(vec![
                        AssistantEvent::TextDelta("The answer is 4.".to_string()),
                        AssistantEvent::Usage(TokenUsage {
                            input_tokens: 24,
                            output_tokens: 4,
                            cache_creation_input_tokens: 1,
                            cache_read_input_tokens: 3,
                        }),
                        AssistantEvent::MessageStop,
                    ])
                }
                _ => Err(RuntimeError::new("unexpected extra API call")),
            }
        }
    }

    struct PromptAllowOnce;

    impl PermissionPrompter for PromptAllowOnce {
        fn decide(&mut self, request: &PermissionRequest) -> PermissionPromptDecision {
            assert_eq!(request.tool_name, "add");
            PermissionPromptDecision::Allow
        }
    }

    #[test]
    fn runs_user_to_tool_to_result_loop_end_to_end_and_tracks_usage() {
        let api_client = ScriptedApiClient { call_count: 0 };
        let tool_executor = StaticToolExecutor::new().register("add", |input| {
            let total = input
                .split(',')
                .map(|part| part.parse::<i32>().expect("input must be valid integer"))
                .sum::<i32>();
            Ok(total.to_string())
        });
        let permission_policy = PermissionPolicy::new(PermissionMode::WorkspaceWrite);
        let system_prompt = SystemPromptBuilder::new()
            .with_project_context(ProjectContext {
                cwd: PathBuf::from("/tmp/project"),
                current_date: "2026-03-31".to_string(),
                git_status: None,
                git_diff: None,
                instruction_files: Vec::new(),
            })
            .with_os("linux", "6.8")
            .build();
        let mut runtime = ConversationRuntime::new(
            Session::new(),
            api_client,
            tool_executor,
            permission_policy,
            system_prompt,
        );

        let summary = runtime
            .run_turn("what is 2 + 2?", Some(&mut PromptAllowOnce))
            .expect("conversation loop should succeed");

        assert_eq!(summary.iterations, 2);
        assert_eq!(summary.assistant_messages.len(), 2);
        assert_eq!(summary.tool_results.len(), 1);
        assert_eq!(runtime.session().messages.len(), 4);
        assert_eq!(summary.usage.output_tokens, 10);
        assert_eq!(summary.auto_compaction, None);
        assert!(matches!(
            runtime.session().messages[1].blocks[1],
            ContentBlock::ToolUse { .. }
        ));
        assert!(matches!(
            runtime.session().messages[2].blocks[0],
            ContentBlock::ToolResult {
                is_error: false,
                ..
            }
        ));
    }

    #[test]
    fn records_denied_tool_results_when_prompt_rejects() {
        struct RejectPrompter;
        impl PermissionPrompter for RejectPrompter {
            fn decide(&mut self, _request: &PermissionRequest) -> PermissionPromptDecision {
                PermissionPromptDecision::Deny {
                    reason: "not now".to_string(),
                }
            }
        }

        struct SingleCallApiClient;
        impl ApiClient for SingleCallApiClient {
            fn stream(&mut self, request: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
                if request
                    .messages
                    .iter()
                    .any(|message| message.role == MessageRole::Tool)
                {
                    return Ok(vec![
                        AssistantEvent::TextDelta("I could not use the tool.".to_string()),
                        AssistantEvent::MessageStop,
                    ]);
                }
                Ok(vec![
                    AssistantEvent::ToolUse {
                        id: "tool-1".to_string(),
                        name: "blocked".to_string(),
                        input: "secret".to_string(),
                    },
                    AssistantEvent::MessageStop,
                ])
            }
        }

        let mut runtime = ConversationRuntime::new(
            Session::new(),
            SingleCallApiClient,
            StaticToolExecutor::new(),
            PermissionPolicy::new(PermissionMode::WorkspaceWrite),
            vec!["system".to_string()],
        );

        let summary = runtime
            .run_turn("use the tool", Some(&mut RejectPrompter))
            .expect("conversation should continue after denied tool");

        assert_eq!(summary.tool_results.len(), 1);
        assert!(matches!(
            &summary.tool_results[0].blocks[0],
            ContentBlock::ToolResult { is_error: true, output, .. } if output == "not now"
        ));
    }

    #[cfg(unix)]
    #[test]
    fn denies_tool_use_when_pre_tool_hook_blocks() {
        struct SingleCallApiClient;
        impl ApiClient for SingleCallApiClient {
            fn stream(&mut self, request: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
                if request
                    .messages
                    .iter()
                    .any(|message| message.role == MessageRole::Tool)
                {
                    return Ok(vec![
                        AssistantEvent::TextDelta("blocked".to_string()),
                        AssistantEvent::MessageStop,
                    ]);
                }
                Ok(vec![
                    AssistantEvent::ToolUse {
                        id: "tool-1".to_string(),
                        name: "blocked".to_string(),
                        input: r#"{"path":"secret.txt"}"#.to_string(),
                    },
                    AssistantEvent::MessageStop,
                ])
            }
        }

        let mut runtime = ConversationRuntime::new_with_features(
            Session::new(),
            SingleCallApiClient,
            StaticToolExecutor::new().register("blocked", |_input| {
                panic!("tool should not execute when hook denies")
            }),
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec!["system".to_string()],
            RuntimeFeatureConfig::default().with_hooks(RuntimeHookConfig::new(
                vec![shell_snippet("printf 'blocked by hook'; exit 2")],
                Vec::new(),
            )),
        );

        let summary = runtime
            .run_turn("use the tool", None)
            .expect("conversation should continue after hook denial");

        assert_eq!(summary.tool_results.len(), 1);
        let ContentBlock::ToolResult {
            is_error, output, ..
        } = &summary.tool_results[0].blocks[0]
        else {
            panic!("expected tool result block");
        };
        assert!(
            *is_error,
            "hook denial should produce an error result: {output}"
        );
        assert!(
            output.contains("denied tool") || output.contains("blocked by hook"),
            "unexpected hook denial output: {output:?}"
        );
    }

    #[test]
    fn appends_post_tool_hook_feedback_to_tool_result() {
        struct TwoCallApiClient {
            calls: usize,
        }

        impl ApiClient for TwoCallApiClient {
            fn stream(&mut self, request: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
                self.calls += 1;
                match self.calls {
                    1 => Ok(vec![
                        AssistantEvent::ToolUse {
                            id: "tool-1".to_string(),
                            name: "add".to_string(),
                            input: r#"{"lhs":2,"rhs":2}"#.to_string(),
                        },
                        AssistantEvent::MessageStop,
                    ]),
                    2 => {
                        assert!(request
                            .messages
                            .iter()
                            .any(|message| message.role == MessageRole::Tool));
                        Ok(vec![
                            AssistantEvent::TextDelta("done".to_string()),
                            AssistantEvent::MessageStop,
                        ])
                    }
                    _ => Err(RuntimeError::new("unexpected extra API call")),
                }
            }
        }

        let mut runtime = ConversationRuntime::new_with_features(
            Session::new(),
            TwoCallApiClient { calls: 0 },
            StaticToolExecutor::new().register("add", |_input| Ok("4".to_string())),
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec!["system".to_string()],
            RuntimeFeatureConfig::default().with_hooks(RuntimeHookConfig::new(
                vec![shell_snippet("printf 'pre hook ran'")],
                vec![shell_snippet("printf 'post hook ran'")],
            )),
        );

        let summary = runtime
            .run_turn("use add", None)
            .expect("tool loop succeeds");

        assert_eq!(summary.tool_results.len(), 1);
        let ContentBlock::ToolResult {
            is_error, output, ..
        } = &summary.tool_results[0].blocks[0]
        else {
            panic!("expected tool result block");
        };
        assert!(
            !*is_error,
            "post hook should preserve non-error result: {output:?}"
        );
        assert!(
            output.contains("4"),
            "tool output missing value: {output:?}"
        );
        assert!(
            output.contains("pre hook ran"),
            "tool output missing pre hook feedback: {output:?}"
        );
        assert!(
            output.contains("post hook ran"),
            "tool output missing post hook feedback: {output:?}"
        );
    }

    #[test]
    fn reconstructs_usage_tracker_from_restored_session() {
        struct SimpleApi;
        impl ApiClient for SimpleApi {
            fn stream(
                &mut self,
                _request: ApiRequest,
            ) -> Result<Vec<AssistantEvent>, RuntimeError> {
                Ok(vec![
                    AssistantEvent::TextDelta("done".to_string()),
                    AssistantEvent::MessageStop,
                ])
            }
        }

        let mut session = Session::new();
        session
            .messages
            .push(crate::session::ConversationMessage::assistant_with_usage(
                vec![ContentBlock::Text {
                    text: "earlier".to_string(),
                }],
                Some(TokenUsage {
                    input_tokens: 11,
                    output_tokens: 7,
                    cache_creation_input_tokens: 2,
                    cache_read_input_tokens: 1,
                }),
            ));

        let runtime = ConversationRuntime::new(
            session,
            SimpleApi,
            StaticToolExecutor::new(),
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec!["system".to_string()],
        );

        assert_eq!(runtime.usage().turns(), 1);
        assert_eq!(runtime.usage().cumulative_usage().total_tokens(), 21);
    }

    #[test]
    fn compacts_session_after_turns() {
        struct SimpleApi;
        impl ApiClient for SimpleApi {
            fn stream(
                &mut self,
                _request: ApiRequest,
            ) -> Result<Vec<AssistantEvent>, RuntimeError> {
                Ok(vec![
                    AssistantEvent::TextDelta("done".to_string()),
                    AssistantEvent::MessageStop,
                ])
            }
        }

        let mut runtime = ConversationRuntime::new(
            Session::new(),
            SimpleApi,
            StaticToolExecutor::new(),
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec!["system".to_string()],
        );
        runtime.run_turn("a", None).expect("turn a");
        runtime.run_turn("b", None).expect("turn b");
        runtime.run_turn("c", None).expect("turn c");

        let result = runtime.compact(CompactionConfig {
            preserve_recent_messages: 2,
            max_estimated_tokens: 1,
            ..CompactionConfig::default()
        });
        assert!(result.summary.contains("Conversation summary"));
        assert_eq!(
            result.compacted_session.messages[0].role,
            MessageRole::System
        );
    }

    #[cfg(windows)]
    fn shell_snippet(script: &str) -> String {
        script.replace('\'', "\"")
    }

    #[cfg(not(windows))]
    fn shell_snippet(script: &str) -> String {
        script.to_string()
    }

    #[test]
    fn auto_compacts_when_cumulative_input_threshold_is_crossed() {
        struct SimpleApi;
        impl ApiClient for SimpleApi {
            fn stream(
                &mut self,
                _request: ApiRequest,
            ) -> Result<Vec<AssistantEvent>, RuntimeError> {
                Ok(vec![
                    AssistantEvent::TextDelta("done".to_string()),
                    AssistantEvent::Usage(TokenUsage {
                        input_tokens: 120_000,
                        output_tokens: 4,
                        cache_creation_input_tokens: 0,
                        cache_read_input_tokens: 0,
                    }),
                    AssistantEvent::MessageStop,
                ])
            }
        }

        let session = Session {
            version: 1,
            meta: Default::default(),
            messages: vec![
                crate::session::ConversationMessage::user_text("one"),
                crate::session::ConversationMessage::assistant(vec![ContentBlock::Text {
                    text: "two".to_string(),
                }]),
                crate::session::ConversationMessage::user_text("three"),
                crate::session::ConversationMessage::assistant(vec![ContentBlock::Text {
                    text: "four".to_string(),
                }]),
            ],
            archived: Vec::new(),
        };

        let mut runtime = ConversationRuntime::new(
            session,
            SimpleApi,
            StaticToolExecutor::new(),
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec!["system".to_string()],
        )
        .with_auto_compaction_input_tokens_threshold(100_000);

        let mut queue = crate::RunQueue::default();
        queue.enqueue_follow_up("after compaction");
        let mut events = Vec::new();
        let summaries = runtime
            .run_turn_with_queue(
                "trigger",
                None,
                &mut queue,
                &RunContext::detached(),
                &mut |event| events.push(event),
            )
            .expect("batch should succeed");
        assert_eq!(summaries.len(), 2);
        assert_eq!(
            summaries[0].auto_compaction,
            Some(AutoCompactionEvent {
                removed_message_count: 2
            })
        );
        assert_eq!(runtime.session().messages[0].role, MessageRole::System);
        let first_compaction = events.iter().position(|e| matches!(e, AgentEvent::CompactionEnd { removed_message_count } if *removed_message_count > 0)).expect("compaction occurred");
        let first_end = events
            .iter()
            .position(|e| matches!(e, AgentEvent::AgentEnd))
            .expect("first end");
        let second_start = events
            .iter()
            .rposition(|e| matches!(e, AgentEvent::AgentStart))
            .expect("second start");
        assert!(first_compaction < first_end && first_end < second_start);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, AgentEvent::AgentSettled))
                .count(),
            1
        );
        assert!(matches!(events.last(), Some(AgentEvent::AgentSettled)));
    }

    #[test]
    fn skips_auto_compaction_below_threshold() {
        struct SimpleApi;
        impl ApiClient for SimpleApi {
            fn stream(
                &mut self,
                _request: ApiRequest,
            ) -> Result<Vec<AssistantEvent>, RuntimeError> {
                Ok(vec![
                    AssistantEvent::TextDelta("done".to_string()),
                    AssistantEvent::Usage(TokenUsage {
                        input_tokens: 99_999,
                        output_tokens: 4,
                        cache_creation_input_tokens: 0,
                        cache_read_input_tokens: 0,
                    }),
                    AssistantEvent::MessageStop,
                ])
            }
        }

        let mut runtime = ConversationRuntime::new(
            Session::new(),
            SimpleApi,
            StaticToolExecutor::new(),
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec!["system".to_string()],
        )
        .with_auto_compaction_input_tokens_threshold(100_000);

        let summary = runtime
            .run_turn("trigger", None)
            .expect("turn should succeed");
        assert_eq!(summary.auto_compaction, None);
        assert_eq!(runtime.session().messages.len(), 2);
    }

    #[test]
    fn auto_compaction_threshold_defaults_and_parses_values() {
        assert_eq!(
            parse_auto_compaction_threshold(None),
            DEFAULT_AUTO_COMPACTION_INPUT_TOKENS_THRESHOLD
        );
        assert_eq!(parse_auto_compaction_threshold(Some("4321")), 4321);
        assert_eq!(
            parse_auto_compaction_threshold(Some("not-a-number")),
            DEFAULT_AUTO_COMPACTION_INPUT_TOKENS_THRESHOLD
        );
    }

    #[test]
    fn from_bash_renders_bounded_text_preserving_tail_and_path() {
        use super::ToolResult;
        use crate::bash::BashCommandOutput;
        let output = BashCommandOutput {
            stdout: format!("start{}ERROR_AT_END", "x".repeat(50_000)),
            stderr: "boom".to_string(),
            interrupted: false,
            is_image: None,
            background_task_id: None,
            backgrounded_by_user: None,
            assistant_auto_backgrounded: None,
            dangerously_disable_sandbox: None,
            return_code_interpretation: Some("exit_code:1".to_string()),
            no_output_expected: None,
            structured_content: None,
            persisted_output_path: None,
            persisted_output_size: None,
            sandbox_status: None,
            raw_output_path: Some("/tmp/out.txt".to_string()),
            exit_code: Some(1),
        };
        let result = ToolResult::from_bash(output, 5);
        assert!(result.output.chars().count() <= 24_200);
        assert!(result.output.contains("ERROR_AT_END"));
        assert!(result.output.contains("/tmp/out.txt"));
        assert!(result.output.contains("exit_code: 1"));
        assert!(result.is_error);
        // 完整 stdout 仍保留在诊断字段供界面展示。
        assert!(result.stdout.len() > 50_000);
    }

    #[test]
    fn in_loop_compaction_bounds_session_when_window_set() {
        use crate::session::ConversationMessage;
        struct SummaryApi;
        impl ApiClient for SummaryApi {
            fn stream(
                &mut self,
                _request: ApiRequest,
            ) -> Result<Vec<AssistantEvent>, RuntimeError> {
                Ok(vec![
                    AssistantEvent::TextDelta("done".to_string()),
                    AssistantEvent::MessageStop,
                ])
            }
        }
        let mut session = Session::new();
        session.messages = (0..10)
            .map(|index| {
                ConversationMessage::user_text(format!("msg{index} {}", "x".repeat(5_000)))
            })
            .collect();
        let mut runtime = ConversationRuntime::new(
            session,
            SummaryApi,
            StaticToolExecutor::new(),
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec!["system".to_string()],
        )
        .with_context_window(2_000);
        let mut events = Vec::new();
        let summary = runtime
            .run_turn_with_context_events(
                "go",
                None,
                &RunContext::detached(),
                &mut |event: AgentEvent| events.push(event),
            )
            .expect("turn should succeed");
        assert!(summary.auto_compaction.is_some());
        assert!(summary.auto_compaction.unwrap().removed_message_count >= 8);
        assert!(runtime.session().messages.len() <= 4);
        let compaction_end = events
            .iter()
            .position(|event| matches!(event, AgentEvent::CompactionEnd { .. }))
            .expect("compaction end");
        let agent_end = events
            .iter()
            .position(|event| matches!(event, AgentEvent::AgentEnd))
            .expect("agent end");
        assert!(compaction_end < agent_end);
    }

    #[test]
    fn doom_loop_guard_warns_then_blocks_repeated_identical_calls() {
        use std::sync::{Arc, Mutex};
        struct LoopingApi {
            step: usize,
        }
        impl ApiClient for LoopingApi {
            fn stream(
                &mut self,
                _request: ApiRequest,
            ) -> Result<Vec<AssistantEvent>, RuntimeError> {
                self.step += 1;
                if self.step <= 5 {
                    Ok(vec![
                        AssistantEvent::ToolUse {
                            id: format!("t{}", self.step),
                            name: "echo".to_string(),
                            input: "{\"value\":1}".to_string(),
                        },
                        AssistantEvent::MessageStop,
                    ])
                } else {
                    Ok(vec![
                        AssistantEvent::TextDelta("changed approach".to_string()),
                        AssistantEvent::MessageStop,
                    ])
                }
            }
        }
        let exec_count = Arc::new(Mutex::new(0usize));
        let exec_clone = Arc::clone(&exec_count);
        let executor = StaticToolExecutor::new().register("echo", move |_| {
            *exec_clone.lock().expect("lock") += 1;
            Ok("ok".to_string())
        });
        let mut runtime = ConversationRuntime::new(
            Session::new(),
            LoopingApi { step: 0 },
            executor,
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec!["system".to_string()],
        );
        let summary = runtime
            .run_turn("repeat", None)
            .expect("turn should complete after doom-loop guard breaks loop");
        // Calls 1..=4 executed; 5th identical call blocked before execution.
        assert_eq!(*exec_count.lock().expect("lock"), 4);
        assert_eq!(summary.tool_results.len(), 5);
        let third_output = match &summary.tool_results[2].blocks[0] {
            ContentBlock::ToolResult {
                output, is_error, ..
            } => (output.as_str(), *is_error),
            other => panic!("unexpected block: {other:?}"),
        };
        assert!(third_output.0.contains("[Doom-Loop Warning]"));
        assert!(!third_output.1);
        let fifth_output = match &summary.tool_results[4].blocks[0] {
            ContentBlock::ToolResult {
                output, is_error, ..
            } => (output.as_str(), *is_error),
            other => panic!("unexpected block: {other:?}"),
        };
        assert!(fifth_output.0.contains("[Doom-Loop Guard]"));
        assert!(fifth_output.1);
    }

    #[test]
    fn failure_circuit_breaker_blocks_fourth_consecutive_identical_failure() {
        use crate::ToolError;
        use std::sync::{Arc, Mutex};
        struct FailingLoopApi {
            step: usize,
        }
        impl ApiClient for FailingLoopApi {
            fn stream(
                &mut self,
                _request: ApiRequest,
            ) -> Result<Vec<AssistantEvent>, RuntimeError> {
                self.step += 1;
                if self.step <= 4 {
                    Ok(vec![
                        AssistantEvent::ToolUse {
                            id: format!("fail_{}", self.step),
                            name: "broken".to_string(),
                            input: "{\"cmd\":\"nope\"}".to_string(),
                        },
                        AssistantEvent::MessageStop,
                    ])
                } else {
                    Ok(vec![
                        AssistantEvent::TextDelta("stopped retrying".to_string()),
                        AssistantEvent::MessageStop,
                    ])
                }
            }
        }
        let exec_count = Arc::new(Mutex::new(0usize));
        let exec_clone = Arc::clone(&exec_count);
        let executor = StaticToolExecutor::new().register("broken", move |_| {
            *exec_clone.lock().expect("lock") += 1;
            Err(ToolError::new("boom"))
        });
        let mut runtime = ConversationRuntime::new(
            Session::new(),
            FailingLoopApi { step: 0 },
            executor,
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec!["system".to_string()],
        );
        let summary = runtime
            .run_turn("try failing tool", None)
            .expect("turn should complete after circuit breaker");
        assert_eq!(*exec_count.lock().expect("lock"), 3);
        let fourth = match &summary.tool_results[3].blocks[0] {
            ContentBlock::ToolResult {
                output, is_error, ..
            } => (output.as_str(), *is_error),
            other => panic!("unexpected block: {other:?}"),
        };
        assert!(fourth.0.contains("[Failure Circuit Breaker]"));
        assert!(fourth.1);
    }

    #[test]
    fn reactive_overflow_recovery_compacts_and_retries_automatically() {
        use crate::session::ConversationMessage;
        struct OverflowThenOkApi {
            attempts: usize,
        }
        impl ApiClient for OverflowThenOkApi {
            fn stream(
                &mut self,
                _request: ApiRequest,
            ) -> Result<Vec<AssistantEvent>, RuntimeError> {
                self.attempts += 1;
                if self.attempts == 1 {
                    return Err(RuntimeError::new(
                        "anthropic api returned 400: Context limit exceeded: context=16384",
                    ));
                }
                Ok(vec![
                    AssistantEvent::TextDelta("recovered".to_string()),
                    AssistantEvent::MessageStop,
                ])
            }
        }
        let mut session = Session::new();
        session.messages = (0..8)
            .map(|index| {
                ConversationMessage::user_text(format!("history-{index} {}", "a".repeat(2_000)))
            })
            .collect();
        let mut runtime = ConversationRuntime::new(
            session,
            OverflowThenOkApi { attempts: 0 },
            StaticToolExecutor::new(),
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec!["system".to_string()],
        );
        let summary = runtime
            .run_turn("continue", None)
            .expect("should compact and succeed automatically on retry");
        assert!(summary.auto_compaction.is_some());
        assert_eq!(
            summary
                .assistant_messages
                .last()
                .and_then(|msg| msg.blocks.first()),
            Some(&ContentBlock::Text {
                text: "recovered".to_string(),
            })
        );
    }

    #[test]
    fn consecutive_read_only_tools_use_parallel_batch_and_preserve_order() {
        use super::{ToolError, ToolExecutor, ToolResult};
        struct MultiReadApi {
            step: usize,
        }
        impl ApiClient for MultiReadApi {
            fn stream(
                &mut self,
                _request: ApiRequest,
            ) -> Result<Vec<AssistantEvent>, RuntimeError> {
                self.step += 1;
                if self.step == 1 {
                    Ok(vec![
                        AssistantEvent::ToolUse {
                            id: "r1".to_string(),
                            name: "read_file".to_string(),
                            input: "{\"path\":\"a.rs\"}".to_string(),
                        },
                        AssistantEvent::ToolUse {
                            id: "r2".to_string(),
                            name: "grep_search".to_string(),
                            input: "{\"pattern\":\"foo\"}".to_string(),
                        },
                        AssistantEvent::ToolUse {
                            id: "r3".to_string(),
                            name: "glob_search".to_string(),
                            input: "{\"pattern\":\"*.rs\"}".to_string(),
                        },
                        AssistantEvent::MessageStop,
                    ])
                } else {
                    Ok(vec![
                        AssistantEvent::TextDelta("all read".to_string()),
                        AssistantEvent::MessageStop,
                    ])
                }
            }
        }
        struct BatchRecordingExecutor {
            batch_sizes: Vec<usize>,
        }
        impl ToolExecutor for BatchRecordingExecutor {
            fn execute(&mut self, tool_name: &str, input: &str) -> Result<String, ToolError> {
                Ok(format!("seq:{tool_name}:{input}"))
            }

            fn supports_parallel_read_only(&self) -> bool {
                true
            }

            fn execute_read_only_batch(
                &mut self,
                calls: &[(&str, &str)],
                _context: &RunContext,
            ) -> Vec<ToolResult> {
                self.batch_sizes.push(calls.len());
                calls
                    .iter()
                    .map(|(name, input)| ToolResult::success(format!("batch:{name}:{input}")))
                    .collect()
            }
        }
        let mut runtime = ConversationRuntime::new(
            Session::new(),
            MultiReadApi { step: 0 },
            BatchRecordingExecutor {
                batch_sizes: Vec::new(),
            },
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec!["system".to_string()],
        );
        let summary = runtime.run_turn("inspect", None).expect("turn ok");
        assert_eq!(runtime.tool_executor.batch_sizes, vec![3]);
        assert_eq!(summary.tool_results.len(), 3);
        let ids: Vec<&str> = summary
            .tool_results
            .iter()
            .filter_map(|msg| match msg.blocks.first() {
                Some(ContentBlock::ToolResult {
                    tool_use_id,
                    output,
                    ..
                }) => {
                    assert!(output.starts_with("batch:"));
                    Some(tool_use_id.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(ids, vec!["r1", "r2", "r3"]);
    }

    #[test]
    fn tree_checkpoint_persists_completed_iterations_before_later_failure() {
        use std::sync::{Arc, Mutex};
        struct FailOnSecondApi {
            step: usize,
        }
        impl ApiClient for FailOnSecondApi {
            fn stream(
                &mut self,
                _request: ApiRequest,
            ) -> Result<Vec<AssistantEvent>, RuntimeError> {
                self.step += 1;
                if self.step == 1 {
                    Ok(vec![
                        AssistantEvent::ToolUse {
                            id: "t1".to_string(),
                            name: "echo".to_string(),
                            input: "{\"v\":1}".to_string(),
                        },
                        AssistantEvent::MessageStop,
                    ])
                } else {
                    Err(RuntimeError::new("simulated crash / network drop"))
                }
            }
        }
        let saved_snapshots = Arc::new(Mutex::new(Vec::new()));
        let snapshots_clone = Arc::clone(&saved_snapshots);
        let executor = StaticToolExecutor::new().register("echo", |_| Ok("step1 ok".to_string()));
        let mut runtime = ConversationRuntime::new(
            Session::new(),
            FailOnSecondApi { step: 0 },
            executor,
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec!["system".to_string()],
        )
        .with_tree_checkpoint(move |tree| {
            snapshots_clone.lock().expect("lock").push(tree.clone());
        });
        let err = runtime.run_turn("long task", None).unwrap_err();
        assert!(err.to_string().contains("simulated crash"));
        let snapshots = saved_snapshots.lock().expect("lock");
        assert_eq!(snapshots.len(), 1);
        let restored = snapshots[0]
            .restore_session()
            .expect("checkpoint tree must be valid and restorable");
        assert_eq!(restored.messages.len(), 3); // user + assistant(tool_use) + tool_result
    }

    #[cfg(unix)]
    #[test]
    fn user_prompt_submit_denies_turn_and_stop_hook_runs_on_completion() {
        struct SimpleHookApi;
        impl ApiClient for SimpleHookApi {
            fn stream(
                &mut self,
                _request: ApiRequest,
            ) -> Result<Vec<AssistantEvent>, RuntimeError> {
                Ok(vec![
                    AssistantEvent::TextDelta("done".to_string()),
                    AssistantEvent::MessageStop,
                ])
            }
        }
        let marker = std::env::temp_dir().join(format!(
            "toy-stop-hook-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        ));
        let denied_cfg = RuntimeFeatureConfig::default().with_hooks(
            RuntimeHookConfig::default()
                .with_user_prompt_submit(vec!["printf 'prompt rejected'; exit 2".to_string()]),
        );
        let mut denied_runtime = ConversationRuntime::new_with_features(
            Session::new(),
            SimpleHookApi,
            StaticToolExecutor::new(),
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec!["system".to_string()],
            denied_cfg,
        );
        let err = denied_runtime.run_turn("blocked", None).unwrap_err();
        assert!(err.to_string().contains("prompt rejected"));
        assert_eq!(denied_runtime.session().messages.len(), 0);

        let stop_cfg = RuntimeFeatureConfig::default().with_hooks(
            RuntimeHookConfig::default().with_stop(vec![format!("touch '{}'", marker.display())]),
        );
        let mut ok_runtime = ConversationRuntime::new_with_features(
            Session::new(),
            SimpleHookApi,
            StaticToolExecutor::new(),
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec!["system".to_string()],
            stop_cfg,
        );
        ok_runtime.run_turn("hello", None).expect("turn succeeds");
        assert!(marker.exists());
        let _ = std::fs::remove_file(&marker);
    }
}
