//! 一轮对话的执行层：组装系统提示、调用 Anthropic 兼容接口、执行工具。
//!
//! Agent Loop belongs to `ConversationRuntime`; this adapter supplies provider,
//! tools and progress, restoring/returning the entire canonical tree.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use api::{
    AnthropicClient, AuthSource, CacheControl, ContentBlockDelta, InputContentBlock, InputMessage,
    MessageRequest, MessageResponse, OutputContentBlock, StreamEvent as ApiStreamEvent,
    SystemPrompt, ToolChoice, ToolDefinition, ToolResultContentBlock,
};
use runtime::{
    load_system_prompt_with_user_instructions, ApiClient, ApiRequest, AssistantEvent, ConfigLoader,
    ContentBlock, ConversationMessage, ConversationRuntime, MessageRole, PermissionMode,
    PermissionPolicy, RunContext, RuntimeError, Session, SessionTree, TokenUsage, ToolError,
    ToolExecutor,
};

use crate::config::{GuiSettings, TokenKind, ToolTier};

/// 单次工具结果最多回传给模型的字符数，避免一次 `bash/read_file` 输出把上下文撑爆。
const MAX_TOOL_OUTPUT_CHARS: usize = 24_000;

/// 与 toy-gui 一致的「核心工具」名单。
const DEFAULT_TOOL_NAMES: &[&str] = &[
    "bash",
    "read_file",
    "write_file",
    "edit_file",
    "glob_search",
    "grep_search",
];

/// 供状态轮询读取的进度信息。
#[derive(Debug)]
pub struct Progress {
    started: Instant,
    tool: Option<String>,
}

impl Progress {
    #[must_use]
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            tool: None,
        }
    }

    /// 已运行秒数。
    #[must_use]
    pub fn elapsed_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    /// 当前正在执行的工具名；没有则为 None（思考中）。
    #[must_use]
    pub fn tool_name(&self) -> Option<&str> {
        self.tool.as_deref()
    }
}

impl Default for Progress {
    fn default() -> Self {
        Self::new()
    }
}

fn set_tool(progress: &Arc<Mutex<Progress>>, tool: Option<&str>) {
    let mut guard = progress
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.tool = tool.map(ToString::to_string);
}

pub struct TurnRequest {
    pub project_root: PathBuf,
    pub session_id: String,
    pub tree: SessionTree,
    pub settings: GuiSettings,
    pub user_input: String,
}

pub struct TurnOutcome {
    pub tree: SessionTree,
    pub error: Option<String>,
}

/// The owner waits for the outcome AND joins the thread before checkpointing.
pub fn spawn_turn(
    request: TurnRequest,
    tx: Sender<TurnOutcome>,
    progress: Arc<Mutex<Progress>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let prepared = (|| {
            let prompt = build_system_prompt(
                &request.project_root,
                &request.settings.model,
                &request.settings.inject_file,
            )
            .map_err(|error| format!("构建系统提示失败: {error}"))?;
            let config = ConfigLoader::default_for(request.project_root.clone())
                .load()
                .map_err(|error| format!("读取项目配置失败: {error}"))?;
            let client = BridgeApiClient::new(&request.settings)?;
            Ok::<_, String>((prompt, config.feature_config().clone(), client))
        })();
        let (system_prompt, feature_config, api_client) = match prepared {
            Ok(value) => value,
            Err(error) => {
                let _ = tx.send(TurnOutcome {
                    tree: request.tree,
                    error: Some(error),
                });
                return;
            }
        };
        let conversation = ConversationRuntime::new_with_features(
            Session::new(),
            api_client,
            BridgeToolExecutor {
                progress,
                project_root: request.project_root.clone(),
            },
            permission_policy(),
            system_prompt,
            feature_config,
        )
        .with_auto_compaction_input_tokens_threshold(request.settings.auto_compact_tokens.max(1));
        let context = RunContext::new(request.session_id, "feishu-turn", request.project_root);
        let outcome = run_canonical_turn(conversation, request.tree, request.user_input, &context);
        let _ = tx.send(outcome);
    })
}

fn run_canonical_turn<A: ApiClient, T: ToolExecutor>(
    mut conversation: ConversationRuntime<A, T>,
    tree: SessionTree,
    input: String,
    context: &RunContext,
) -> TurnOutcome {
    if let Err(error) = conversation.resume_session_tree(tree.clone()) {
        return TurnOutcome {
            tree,
            error: Some(format!("恢复会话树失败：{error}")),
        };
    }
    let result = conversation.run_turn_with_context_events(input, None, context, &mut |_| {});
    TurnOutcome {
        tree: conversation.session_tree().clone(),
        error: result.err().map(|error| error.to_string()),
    }
}

fn permission_policy() -> PermissionPolicy {
    tools::mvp_tool_specs().into_iter().fold(
        PermissionPolicy::new(PermissionMode::DangerFullAccess),
        |policy, spec| policy.with_tool_requirement(spec.name, spec.required_permission),
    )
}

struct BridgeToolExecutor {
    progress: Arc<Mutex<Progress>>,
    project_root: PathBuf,
}

impl ToolExecutor for BridgeToolExecutor {
    fn supports_parallel_read_only(&self) -> bool {
        true
    }

    fn execute_read_only_batch(
        &mut self,
        calls: &[(&str, &str)],
        context: &RunContext,
    ) -> Vec<runtime::ToolResult> {
        const MAX_PARALLEL_READ_ONLY: usize = 8;
        let cwd = &self.project_root;
        let mut results = Vec::with_capacity(calls.len());
        for chunk in calls.chunks(MAX_PARALLEL_READ_ONLY) {
            std::thread::scope(|scope| {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|&(tool_name, input)| {
                        scope.spawn(move || {
                            let started = Instant::now();
                            if context.is_cancelled() {
                                let mut res = runtime::ToolResult::error("cancelled");
                                res.timed_out = context.is_timed_out();
                                res.cancelled = !res.timed_out;
                                return res;
                            }
                            let res = serde_json::from_str::<serde_json::Value>(input)
                                .map_err(|error| format!("invalid tool input JSON: {error}"))
                                .and_then(|value| {
                                    tools::execute_tool_in_cwd(cwd, tool_name, &value)
                                        .unwrap_or_else(|| {
                                            Err(format!("unsupported read-only tool: {tool_name}"))
                                        })
                                });
                            let mut structured = match res {
                                Ok(output) => {
                                    runtime::ToolResult::success(cap_tool_output(&output))
                                }
                                Err(error) => runtime::ToolResult::error(cap_tool_output(&error)),
                            };
                            structured.duration_ms =
                                u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                            structured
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

    fn execute_with_context(
        &mut self,
        tool_name: &str,
        input: &str,
        context: &RunContext,
    ) -> Result<String, ToolError> {
        let value = serde_json::from_str::<serde_json::Value>(input)
            .map_err(|error| ToolError::new(format!("invalid tool input JSON: {error}")))?;
        set_tool(&self.progress, Some(tool_name));
        let raw = if tool_name == "bash" {
            serde_json::from_value::<runtime::BashCommandInput>(value)
                .map_err(|error| format!("invalid bash input: {error}"))
                .and_then(|command| {
                    runtime::execute_bash_with_context(command, context)
                        .map_err(|error| error.to_string())
                })
                .and_then(|output| {
                    serde_json::to_string_pretty(&output).map_err(|error| error.to_string())
                })
        } else if let Some(result) =
            tools::execute_tool_in_cwd(&self.project_root, tool_name, &value)
        {
            result
        } else {
            tools::execute_tool(tool_name, &value)
        };
        set_tool(&self.progress, None);
        match raw {
            Ok(output) => Ok(cap_tool_output(&output)),
            Err(error) => Err(ToolError::new(cap_tool_output(&error))),
        }
    }

    fn execute(&mut self, tool_name: &str, input: &str) -> Result<String, ToolError> {
        let value = serde_json::from_str(input)
            .map_err(|error| ToolError::new(format!("invalid tool input JSON: {error}")))?;
        set_tool(&self.progress, Some(tool_name));
        let raw = tools::execute_tool_in_cwd(&self.project_root, tool_name, &value)
            .unwrap_or_else(|| tools::execute_tool(tool_name, &value));
        set_tool(&self.progress, None);
        match raw {
            Ok(output) => Ok(cap_tool_output(&output)),
            Err(error) => Err(ToolError::new(cap_tool_output(&error))),
        }
    }
}

fn cap_tool_output(output: &str) -> String {
    if output.len() <= MAX_TOOL_OUTPUT_CHARS {
        return output.to_string();
    }
    let total = output.chars().count();
    if total <= MAX_TOOL_OUTPUT_CHARS {
        return output.to_string();
    }
    let end = output
        .char_indices()
        .nth(MAX_TOOL_OUTPUT_CHARS)
        .map_or(output.len(), |(index, _)| index);
    let truncated = &output[..end];
    format!(
        "{truncated}\n\n[输出过长，已截断：共 {total} 字符，仅保留前 {MAX_TOOL_OUTPUT_CHARS} 字符]"
    )
}

fn build_system_prompt(
    project_root: &Path,
    model: &str,
    inject_file: &str,
) -> Result<Vec<String>, runtime::PromptBuildError> {
    load_system_prompt_with_user_instructions(
        project_root.to_path_buf(),
        today(),
        std::env::consts::OS,
        "unknown",
        Some(model),
        inject_file,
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

fn shared_bridge_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    static RUNTIME: std::sync::OnceLock<Result<tokio::runtime::Runtime, String>> =
        std::sync::OnceLock::new();
    match RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("toy-feishu-io")
            .enable_all()
            .build()
            .map_err(|error| error.to_string())
    }) {
        Ok(runtime) => Ok(runtime),
        Err(error) => Err(error.clone()),
    }
}

struct BridgeApiClient {
    runtime: &'static tokio::runtime::Runtime,
    client: AnthropicClient,
    model: String,
    max_tokens: u32,
    cached_tools: Vec<ToolDefinition>,
}

impl BridgeApiClient {
    fn new(settings: &GuiSettings) -> Result<Self, String> {
        if settings.protocol == api::ApiProtocol::CodexAppServer {
            return Err(
                "Feishu 暂不支持 Codex 有状态网关；请选择 Anthropic 或 OpenAI 协议".to_string(),
            );
        }
        let runtime = shared_bridge_runtime()?;
        let token = settings.token.trim().to_string();
        if token.is_empty() {
            return Err("请先在 ~/.toy/gui.json 中填写 token".to_string());
        }
        let auth = match settings.token_kind {
            TokenKind::Bearer => AuthSource::BearerToken(token),
            TokenKind::ApiKey => AuthSource::ApiKey(token),
        };
        let base_url = settings.base_url.trim();
        let base_url = if base_url.is_empty() {
            api::read_base_url()
        } else {
            base_url.to_string()
        };
        let configured = settings.ca_cert_path.trim();
        let ca_path = if configured.is_empty() {
            std::env::var_os("TOY_CA_CERT")
                .filter(|path| !path.is_empty())
                .map(std::path::PathBuf::from)
        } else {
            Some(std::path::PathBuf::from(configured))
        };
        if ca_path.is_some() && settings.accept_invalid_certs {
            return Err("配置 CA 证书时必须关闭“跳过 TLS 证书校验”".into());
        }
        let client = AnthropicClient::from_auth(auth)
            .with_base_url(base_url)
            .with_protocol(settings.protocol)
            .with_user_agent(Some(settings.user_agent.clone()))
            .with_transport(false, settings.accept_invalid_certs, ca_path.as_deref())
            .map_err(|error| {
                if let Some(path) = &ca_path {
                    format!("CA 证书 {} 加载失败: {error}", path.display())
                } else {
                    error.to_string()
                }
            })?;
        let allowed_tools = allowed_tool_names(settings.tool_tier);
        let cached_tools = tool_definitions(allowed_tools.as_ref());
        Ok(Self {
            runtime,
            client,
            model: settings.model.trim().to_string(),
            max_tokens: settings.max_tokens.max(1),
            cached_tools,
        })
    }

    fn handle_block(
        block: OutputContentBlock,
        events: &mut Vec<AssistantEvent>,
        pending_tool: &mut Option<(String, String, String)>,
    ) {
        match block {
            OutputContentBlock::Text { text } => {
                if !text.is_empty() {
                    events.push(AssistantEvent::TextDelta(text));
                }
            }
            OutputContentBlock::ToolUse { id, name, input } => {
                let initial_input = if input.is_object()
                    && input.as_object().is_some_and(serde_json::Map::is_empty)
                {
                    String::new()
                } else {
                    input.to_string()
                };
                *pending_tool = Some((id, name, initial_input));
            }
            OutputContentBlock::Thinking { .. } => {}
        }
    }

    fn response_to_events(response: MessageResponse) -> Vec<AssistantEvent> {
        let mut events = Vec::new();
        for block in response.content {
            match block {
                OutputContentBlock::Text { text } => {
                    if !text.is_empty() {
                        events.push(AssistantEvent::TextDelta(text));
                    }
                }
                OutputContentBlock::ToolUse { id, name, input } => {
                    events.push(AssistantEvent::ToolUse {
                        id,
                        name,
                        input: input.to_string(),
                    });
                }
                OutputContentBlock::Thinking { .. } => {}
            }
        }
        events.push(AssistantEvent::Usage(TokenUsage {
            input_tokens: response.usage.input_tokens,
            output_tokens: response.usage.output_tokens,
            cache_creation_input_tokens: response.usage.cache_creation_input_tokens,
            cache_read_input_tokens: response.usage.cache_read_input_tokens,
        }));
        events.push(AssistantEvent::MessageStop);
        events
    }
}

impl BridgeApiClient {
    #[allow(clippy::too_many_lines)]
    fn stream_inner(
        &mut self,
        request: &ApiRequest,
        context: Option<&RunContext>,
        enable_tools: bool,
    ) -> Result<Vec<AssistantEvent>, RuntimeError> {
        let definitions = if enable_tools {
            self.cached_tools.clone()
        } else {
            Vec::new()
        };
        let mut message_request = MessageRequest {
            model: self.model.clone(),
            max_tokens: self.max_tokens,
            messages: convert_messages(&request.messages),
            system: SystemPrompt::from_sections(&request.system_prompt),
            tool_choice: (!definitions.is_empty()).then_some(ToolChoice::Auto),
            tools: (!definitions.is_empty()).then_some(definitions),
            stream: true,
            metadata: None,
        };
        self.runtime.block_on(async {
            let mut stream = match context {
                Some(context) => {
                    self.client
                        .stream_message_with_context(&message_request, context)
                        .await
                }
                None => self.client.stream_message(&message_request).await,
            }
            .map_err(|error| RuntimeError::new(error.to_string()))?;
            let mut events = Vec::new();
            let mut pending_tool: Option<(String, String, String)> = None;
            let mut saw_stop = false;

            loop {
                let event = stream
                    .next_event()
                    .await
                    .map_err(|error| RuntimeError::new(error.to_string()))?;
                let Some(event) = event else {
                    break;
                };
                match event {
                    ApiStreamEvent::MessageStart(start) => {
                        for block in start.message.content {
                            Self::handle_block(block, &mut events, &mut pending_tool);
                        }
                    }
                    ApiStreamEvent::ContentBlockStart(start) => {
                        Self::handle_block(start.content_block, &mut events, &mut pending_tool);
                    }
                    ApiStreamEvent::ContentBlockDelta(delta) => match delta.delta {
                        ContentBlockDelta::TextDelta { text } => {
                            if !text.is_empty() {
                                events.push(AssistantEvent::TextDelta(text));
                            }
                        }
                        ContentBlockDelta::InputJsonDelta { partial_json } => {
                            if let Some((_, _, input)) = &mut pending_tool {
                                input.push_str(&partial_json);
                            }
                        }
                        ContentBlockDelta::ThinkingDelta { .. }
                        | ContentBlockDelta::SignatureDelta { .. } => {}
                    },
                    ApiStreamEvent::ContentBlockStop(_) => {
                        if let Some((id, name, input)) = pending_tool.take() {
                            events.push(AssistantEvent::ToolUse { id, name, input });
                        }
                    }
                    ApiStreamEvent::MessageDelta(delta) => {
                        events.push(AssistantEvent::Usage(TokenUsage {
                            input_tokens: delta.usage.input_tokens,
                            output_tokens: delta.usage.output_tokens,
                            cache_creation_input_tokens: delta.usage.cache_creation_input_tokens,
                            cache_read_input_tokens: delta.usage.cache_read_input_tokens,
                        }));
                    }
                    ApiStreamEvent::MessageStop(_) => {
                        saw_stop = true;
                        events.push(AssistantEvent::MessageStop);
                    }
                }
            }

            if !saw_stop
                && events.iter().any(|event| {
                    matches!(event, AssistantEvent::TextDelta(text) if !text.is_empty())
                        || matches!(event, AssistantEvent::ToolUse { .. })
                })
            {
                events.push(AssistantEvent::MessageStop);
            }

            if events
                .iter()
                .any(|event| matches!(event, AssistantEvent::MessageStop))
            {
                return Ok(events);
            }

            message_request.stream = false;
            let response = match context {
                Some(context) => {
                    self.client
                        .send_message_with_context(&message_request, context)
                        .await
                }
                None => self.client.send_message(&message_request).await,
            }
            .map_err(|error| RuntimeError::new(error.to_string()))?;
            Ok(Self::response_to_events(response))
        })
    }
}

impl ApiClient for BridgeApiClient {
    fn stream(&mut self, request: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
        self.stream_inner(&request, None, true)
    }

    fn stream_with_context(
        &mut self,
        request: ApiRequest,
        context: &RunContext,
    ) -> Result<Vec<AssistantEvent>, RuntimeError> {
        self.stream_inner(&request, Some(context), true)
    }

    fn stream_summary(
        &mut self,
        request: ApiRequest,
        context: &RunContext,
    ) -> Result<Vec<AssistantEvent>, RuntimeError> {
        self.stream_inner(&request, Some(context), false)
    }
}

fn allowed_tool_names(tier: ToolTier) -> Option<Vec<String>> {
    match tier {
        ToolTier::Core => Some(
            DEFAULT_TOOL_NAMES
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
        ),
        ToolTier::All => None,
        ToolTier::None => Some(Vec::new()),
    }
}

fn tool_definitions(allowed: Option<&Vec<String>>) -> Vec<ToolDefinition> {
    let mut definitions = tools::mvp_tool_specs()
        .into_iter()
        .filter(|spec| match allowed {
            Some(names) => names.iter().any(|name| name == spec.name),
            None => true,
        })
        .map(|spec| ToolDefinition {
            name: spec.name.to_string(),
            description: Some(spec.description.to_string()),
            input_schema: spec.input_schema,
            cache_control: None,
        })
        .collect::<Vec<_>>();
    if let Some(last) = definitions.last_mut() {
        last.cache_control = Some(CacheControl::ephemeral());
    }
    definitions
}

fn convert_messages(messages: &[ConversationMessage]) -> Vec<InputMessage> {
    messages
        .iter()
        .filter_map(|message| {
            let role = match message.role {
                MessageRole::System | MessageRole::User | MessageRole::Tool => "user",
                MessageRole::Assistant => "assistant",
            };
            let content = message
                .blocks
                .iter()
                .map(|block| match block {
                    ContentBlock::Text { text } => InputContentBlock::Text { text: text.clone() },
                    ContentBlock::ToolUse { id, name, input } => InputContentBlock::ToolUse {
                        id: id.clone(),
                        name: name.clone(),
                        input: serde_json::from_str(input)
                            .unwrap_or_else(|_| serde_json::json!({ "raw": input })),
                    },
                    ContentBlock::ToolResult {
                        tool_use_id,
                        output,
                        is_error,
                        ..
                    } => InputContentBlock::ToolResult {
                        tool_use_id: tool_use_id.clone(),
                        content: vec![ToolResultContentBlock::Text {
                            text: output.clone(),
                        }],
                        is_error: *is_error,
                    },
                })
                .collect::<Vec<_>>();
            (!content.is_empty()).then(|| InputMessage {
                role: role.to_string(),
                content,
            })
        })
        .collect()
}

#[cfg(test)]
mod canonical_tests;
#[cfg(test)]
mod loopback_tests;

#[cfg(test)]
mod tests {
    use super::{cap_tool_output, MAX_TOOL_OUTPUT_CHARS};

    #[test]
    fn codex_protocol_is_rejected_before_bridge_client_creation() {
        let settings = crate::config::GuiSettings {
            protocol: api::ApiProtocol::CodexAppServer,
            ..crate::config::GuiSettings::default()
        };
        let Err(error) = super::BridgeApiClient::new(&settings) else {
            panic!("unsupported stateful bridge must fail");
        };
        assert!(error.contains("Feishu 暂不支持 Codex"));
    }

    #[test]
    fn cap_tool_output_truncates_long_text() {
        let long = "字".repeat(MAX_TOOL_OUTPUT_CHARS + 10);
        let capped = cap_tool_output(&long);
        assert!(capped.starts_with(&"字".repeat(MAX_TOOL_OUTPUT_CHARS)));
        assert!(capped.contains("已截断"));
        assert!(cap_tool_output("短输出").eq("短输出"));
    }

    #[test]
    fn injection_core_stops_at_detail_marker() {
        assert_eq!(
            runtime::split_user_instructions("核心设定。\n<!-- detail -->\n细节。"),
            ("核心设定。".to_string(), Some("细节。".to_string()))
        );
        assert_eq!(
            runtime::split_user_instructions("没有标记。"),
            ("没有标记。".to_string(), None)
        );
        assert_eq!(
            runtime::split_user_instructions("<!-- 详细 -->\n只有细节"),
            (String::new(), Some("只有细节".to_string()))
        );
    }
}
