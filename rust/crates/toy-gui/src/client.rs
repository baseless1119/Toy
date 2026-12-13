use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use api::{
    AnthropicClient, AuthSource, CacheControl, ContentBlockDelta, InputContentBlock, InputMessage,
    MessageRequest, MessageResponse, OutputContentBlock, StreamEvent as ApiStreamEvent,
    SystemPrompt, ToolChoice, ToolDefinition, ToolResultContentBlock,
};
use runtime::{
    ApiClient, ApiRequest, AssistantEvent, ContentBlock, ConversationMessage, MessageRole,
    RunContext, RuntimeError, Session, TokenBudget, TokenUsage,
};

use crate::settings::{ApiProtocol, Settings, TokenKind};
use crate::worker::UiEvent;

#[cfg(test)]
#[path = "client_network_tests.rs"]
mod network_tests;
#[cfg(test)]
#[path = "client_stream_tests.rs"]
mod stream_tests;

pub(crate) fn shared_tokio_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
    match RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("toy-gui-io")
            .enable_all()
            .build()
            .map_err(|error| error.to_string())
    }) {
        Ok(runtime) => Ok(runtime),
        Err(error) => Err(error.clone()),
    }
}

pub struct GuiApiClient {
    mcp: Option<tools::mcp_host::McpHostHandle>,
    runtime: &'static tokio::runtime::Runtime,
    client: AnthropicClient,
    model: String,
    max_tokens: u32,
    show_thinking: bool,
    thinking: std::cell::RefCell<String>,
    context_window: usize,
    allowed_tools: Option<Vec<String>>,
    cached_tools: Vec<ToolDefinition>,
    cached_tool_tokens: usize,
    /// 启用 Trae 反代时使用的稳定客户端标识；其它接口保持 `None`。
    session_user: Option<String>,
    /// Codex 网关是有状态的：调用方能通过重建远端线程从上下文耗尽中恢复。
    stateful_gateway: bool,
    cancel: Arc<AtomicBool>,
    tx: Sender<UiEvent>,
}

impl GuiApiClient {
    pub fn new(
        settings: &Settings,
        tx: Sender<UiEvent>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let runtime = shared_tokio_runtime()?;
        let token = settings.token.trim().to_string();
        if token.is_empty() {
            return Err("请先在设置中填写 API Token".to_string());
        }
        let client = metadata_client(settings)?;
        let allowed_tools = allowed_tool_names(settings);
        let cached_tools = tool_definitions(allowed_tools.as_ref(), None);
        let cached_tool_tokens = serde_json::to_string(&cached_tools)
            .map_or(0, |value| runtime::estimate_text_tokens(&value));
        Ok(Self {
            mcp: None,
            runtime,
            client,
            model: settings.model.trim().to_string(),
            max_tokens: settings.max_tokens.max(1),
            show_thinking: settings.show_thinking,
            thinking: std::cell::RefCell::default(),
            context_window: settings.context_window.max(1) as usize,
            allowed_tools,
            cached_tools,
            cached_tool_tokens,
            session_user: settings
                .endpoint_kind
                .is_trae_proxy()
                .then(|| client_identity(settings)),
            stateful_gateway: settings.protocol == ApiProtocol::CodexAppServer,
            cancel,
            tx,
        })
    }

    pub(crate) fn with_mcp(mut self, mcp: Option<tools::mcp_host::McpHostHandle>) -> Self {
        self.mcp = mcp;
        self.cached_tools = tool_definitions(self.allowed_tools.as_ref(), self.mcp.as_ref());
        self.cached_tool_tokens = serde_json::to_string(&self.cached_tools)
            .map_or(0, |value| runtime::estimate_text_tokens(&value));
        self
    }

    pub(crate) fn agent_backend(&self, mode: runtime::PermissionMode) -> tools::AgentBackend {
        tools::AgentBackend::new(
            self.client.clone(),
            self.model.clone(),
            self.max_tokens,
            mode,
        )
        .with_mcp(self.mcp.clone())
    }

    fn emit(&self, event: UiEvent) {
        if let UiEvent::ThinkingDelta(text) = &event {
            crate::app::append_bounded(&mut self.thinking.borrow_mut(), text, 80_000);
        }
        let _ = self.tx.send(event);
    }

    /// Trae 反代按 `metadata.user_id` 识别客户端、按 `metadata.session_id` 恢复会话。
    fn request_metadata(&self, context: &RunContext) -> Option<serde_json::Value> {
        let user_id = self.session_user.as_deref()?;
        let mut metadata = serde_json::Map::new();
        metadata.insert(
            "user_id".to_string(),
            serde_json::Value::String(user_id.to_string()),
        );
        if !context.session_id().is_empty() {
            metadata.insert(
                "session_id".to_string(),
                serde_json::Value::String(context.session_id().to_string()),
            );
        }
        Some(serde_json::Value::Object(metadata))
    }
}

pub(crate) fn metadata_client(settings: &Settings) -> Result<AnthropicClient, String> {
    let token = settings.token.trim().to_string();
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
    let client = AnthropicClient::from_auth(auth)
        .with_base_url(base_url)
        .with_protocol(settings.protocol)
        .with_user_agent(Some(settings.user_agent.clone()));
    configure_transport(client, settings, std::env::var_os("TOY_CA_CERT"))
}

pub(crate) fn validate_transport(settings: &Settings) -> Result<(), String> {
    configure_transport(
        AnthropicClient::from_auth(AuthSource::None),
        settings,
        std::env::var_os("TOY_CA_CERT"),
    )
    .map(|_| ())
}

fn configure_transport(
    client: AnthropicClient,
    settings: &Settings,
    env_ca: Option<std::ffi::OsString>,
) -> Result<AnthropicClient, String> {
    let explicit = settings.ca_cert_path.trim();
    let ca = if explicit.is_empty() {
        env_ca.map(std::path::PathBuf::from)
    } else {
        Some(std::path::PathBuf::from(explicit))
    };
    if ca.is_some() && settings.accept_invalid_certs {
        return Err("配置 CA 证书时必须关闭“跳过 TLS 证书校验”".into());
    }
    client
        .with_transport(
            settings.no_proxy,
            settings.accept_invalid_certs,
            ca.as_deref(),
        )
        .map_err(|error| {
            if let Some(path) = &ca {
                format!("CA 证书 {} 加载失败: {error}", path.display())
            } else {
                error.to_string()
            }
        })
}

#[cfg(test)]
mod redteam_tool_tests {
    use super::*;

    #[test]
    fn core_tier_exposes_agent_only_while_redteam_mode_is_enabled() {
        let mut settings = Settings::default();
        for enabled in [false, true, false] {
            settings.redteam_enabled = enabled;
            let names = allowed_tool_names(&settings).unwrap();
            assert_eq!(names.iter().any(|name| name == "Agent"), enabled);
            for name in DEFAULT_TOOL_NAMES {
                assert!(names.iter().any(|value| value == name));
            }
            let definitions = tool_definitions(Some(&names), None);
            assert_eq!(
                definitions
                    .iter()
                    .any(|definition| definition.name == "Agent"),
                enabled
            );
        }
        settings.tool_tier = crate::settings::ToolTier::All;
        assert!(allowed_tool_names(&settings).is_none());
    }
}

pub fn allowed_tool_names(settings: &Settings) -> Option<Vec<String>> {
    match settings.tool_tier {
        crate::settings::ToolTier::Core => {
            let mut names = DEFAULT_TOOL_NAMES
                .iter()
                .map(|name| (*name).to_string())
                .collect::<Vec<_>>();
            if settings.redteam_enabled {
                names.push("Agent".into());
            }
            Some(names)
        }
        crate::settings::ToolTier::None => Some(Vec::new()),
        crate::settings::ToolTier::All => None,
    }
}

/// 反代客户端标识：优先使用配置值，其次取系统用户名。
fn client_identity(settings: &Settings) -> String {
    let configured = settings.client_id.trim();
    if !configured.is_empty() {
        return configured.to_string();
    }
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "toy".to_string())
}

pub const DEFAULT_TOOL_NAMES: &[&str] = &[
    "bash",
    "read_file",
    "write_file",
    "edit_file",
    "glob_search",
    "grep_search",
    "SubmitPlan",
];

/// 上游偶发 502/503/过载时的重试间隔。
const STREAM_INITIAL_RETRY_DELAY: Duration = Duration::from_secs(120);
const STREAM_MAX_RETRY_DELAY: Duration = Duration::from_secs(480);
/// 连续失败的最大重试次数（首次请求之外）。
const STREAM_MAX_RETRIES: u32 = 5;
/// 一轮请求内重试等待的总时长上限，避免临时错误风暴导致长时间白等。
const STREAM_RETRY_TOTAL_BUDGET: Duration = Duration::from_secs(600);

/// 正文中出现即视为过载/网络抖动的特征（不区分大小写）。
/// 反代可能用 403 携带这类正文表示繁忙，因此不能仅凭状态码判定。
const TRANSIENT_BODY_MARKERS: &[&str] = &[
    "busy",
    "overloaded",
    "rate limit",
    "temporarily",
    "繁忙",
    "timed out",
    "timeout",
    "connection",
    "broken pipe",
    "network",
    "http error",
];

/// 鉴权/权限失败特征：这类错误等待无法恢复，必须立即失败。
const AUTH_FAILURE_MARKERS: &[&str] = &[
    "returned 401",
    "returned 403",
    "authentication_error",
    "permission_error",
    "invalid api key",
    "invalid_api_key",
    "invalid x-api-key",
    "unauthorized",
];

/// 从 api 错误文本（形如 `anthropic api returned 502 ...`）解析 HTTP 状态码。
fn returned_status(lower_message: &str) -> Option<u16> {
    let tail = lower_message.split_once("returned ")?.1;
    let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn is_transient_error(error: &RuntimeError) -> bool {
    let message = error.to_string();
    if message.contains("已停止生成") || message.contains("请求已超时") || message.contains("取消")
    {
        return false;
    }
    if is_context_overflow_message(&message) || is_gateway_turn_timeout_message(&message) {
        return false;
    }
    let lower = message.to_ascii_lowercase();
    let transient_body = TRANSIENT_BODY_MARKERS
        .iter()
        .any(|marker| lower.contains(marker));
    // 鉴权/权限失败且正文没有过载特征：立即失败，不重试。
    if !transient_body
        && AUTH_FAILURE_MARKERS
            .iter()
            .any(|marker| lower.contains(marker))
    {
        return false;
    }
    if transient_body {
        return true;
    }
    match returned_status(&lower) {
        // 529 是 Anthropic 的 overloaded，与 5xx 同属可重试过载。
        Some(status) => matches!(status, 408 | 409 | 429 | 500 | 502 | 503 | 504 | 529),
        None => false,
    }
}

/// 第 attempt 次重试的基础退避（指数增长，封顶）。
fn retry_base_delay(attempt: u32) -> Duration {
    (STREAM_INITIAL_RETRY_DELAY * (1 << (attempt - 1))).min(STREAM_MAX_RETRY_DELAY)
}

/// 在基础退避上叠加等量抖动（落在 [base/2, base)），避免多客户端同步重试。
fn jittered_delay(base: Duration) -> Duration {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.subsec_nanos());
    let half = base / 2;
    half + half.mul_f64(f64::from(nanos % 1000) / 1000.0)
}

/// 上游会话线程已耗尽模型上下文窗口的错误特征。这类错误无法靠等待恢复：
/// 必须压缩本地历史，或让 Codex 网关重建远端线程。
pub(crate) fn reported_context_limit(message: &str) -> Option<u32> {
    let lower = message.to_ascii_lowercase();
    let number = if let Some((_, tail)) = lower.split_once("context limit exceeded:") {
        tail.split(['.', '\n'])
            .next()?
            .split(',')
            .find_map(|field| {
                let (name, value) = field.split_once('=')?;
                (name.trim() == "context").then_some(value)
            })?
    } else {
        lower
            .split_once("input exceeds the context limit (")?
            .1
            .split_once(" tokens)")?
            .0
    };
    number
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|n| (1000..=100_000_000).contains(n))
}

pub(crate) fn is_context_overflow_message(message: &str) -> bool {
    const MARKERS: &[&str] = &[
        "ran out of room in the model's context window",
        "remote compact task",
        "prompt is too long",
        "input is too long",
        "input exceeds the context limit",
        "context limit exceeded:",
        "request_too_large",
        "context_length_exceeded",
        "exceeds the maximum number of tokens",
        "too many tokens",
        "returned 413",
    ];
    let lower = message.to_ascii_lowercase();
    MARKERS.iter().any(|marker| lower.contains(marker))
}

/// 网关重启或线程过期：旧远端线程不存在，重建线程并重放历史即可恢复。
pub(crate) fn is_remote_thread_lost_message(message: &str) -> bool {
    const MARKERS: &[&str] = &[
        "unknown thread",
        "thread not found",
        "no such thread",
        "unknown session",
        "session not found",
        "thread has expired",
        "session has expired",
    ];
    let lower = message.to_ascii_lowercase();
    MARKERS.iter().any(|marker| lower.contains(marker))
}

/// 网关等待 Codex 本轮完成超时：本轮可能仍在远端执行，必须换新线程重试。
pub(crate) fn is_gateway_turn_timeout_message(message: &str) -> bool {
    message.contains("Timed out waiting for the Codex turn")
}

fn has_payload(events: &[AssistantEvent]) -> bool {
    events.iter().any(|event| {
        matches!(event, AssistantEvent::TextDelta(text) if !text.is_empty())
            || matches!(event, AssistantEvent::ToolUse { .. })
    })
}

fn wait_before_retry(context: &RunContext, delay: Duration) -> bool {
    let deadline = Instant::now() + delay;
    while Instant::now() < deadline {
        if context.is_cancelled() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

fn tool_definitions(
    allowed: Option<&Vec<String>>,
    mcp: Option<&tools::mcp_host::McpHostHandle>,
) -> Vec<ToolDefinition> {
    let mut definitions = tools::api_tool_definitions(allowed.map(Vec::as_slice));
    if let Some(mcp) = mcp {
        definitions.extend(mcp.tool_definitions());
    }
    if let Some(last) = definitions.last_mut() {
        last.cache_control = Some(CacheControl::ephemeral());
    }
    definitions
}

impl ApiClient for GuiApiClient {
    fn take_display_thinking(&mut self) -> String {
        self.thinking.take()
    }
    fn stream(&mut self, request: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
        self.stream_with_context(
            request,
            &RunContext::detached().with_cancellation(self.cancel.clone()),
        )
    }

    fn stream_with_context(
        &mut self,
        request: ApiRequest,
        context: &RunContext,
    ) -> Result<Vec<AssistantEvent>, RuntimeError> {
        self.stream_with_text_events(request, context, &mut |_| {})
    }

    fn stream_with_text_events(
        &mut self,
        request: ApiRequest,
        context: &RunContext,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<Vec<AssistantEvent>, RuntimeError> {
        let mut attempt = 0;
        let mut overflow_retried = false;
        let mut total_retry_delay = Duration::ZERO;
        loop {
            self.thinking.get_mut().clear();
            let mut delivered = false;
            let result = {
                let mut track = |text: &str| {
                    delivered = true;
                    on_text(text);
                };
                self.stream_once(&request, context, &mut track, true)
            };
            let error = match result {
                Ok(events) => return Ok(events),
                Err(error) => error,
            };
            // 上下文耗尽或远端线程丢失：网关协议可在 api 层丢弃旧线程后
            // 立即换新线程重试一次；其它协议重试同一请求不会成功。
            let message = error.to_string();
            if is_context_overflow_message(&message)
                || is_remote_thread_lost_message(&message)
                || is_gateway_turn_timeout_message(&message)
            {
                if !self.stateful_gateway || overflow_retried || delivered || context.is_cancelled()
                {
                    return Err(error);
                }
                overflow_retried = true;
                self.emit(UiEvent::RetryScheduled {
                    attempt: 1,
                    max_attempts: 1,
                    delay_secs: 0,
                    error: message,
                });
                continue;
            }
            // 只有在上游尚未返回任何文本时才重试，避免重复输出。
            if attempt >= STREAM_MAX_RETRIES
                || delivered
                || context.is_cancelled()
                || !is_transient_error(&error)
                || total_retry_delay >= STREAM_RETRY_TOTAL_BUDGET
            {
                return Err(error);
            }
            attempt += 1;
            let delay = jittered_delay(retry_base_delay(attempt))
                .min(STREAM_RETRY_TOTAL_BUDGET.saturating_sub(total_retry_delay));
            total_retry_delay += delay;
            self.emit(UiEvent::RetryScheduled {
                attempt,
                max_attempts: STREAM_MAX_RETRIES,
                delay_secs: delay.as_secs(),
                error: error.to_string(),
            });
            if !wait_before_retry(context, delay) {
                return Err(RuntimeError::new("已停止生成"));
            }
        }
    }

    fn stream_summary(
        &mut self,
        request: ApiRequest,
        context: &RunContext,
    ) -> Result<Vec<AssistantEvent>, RuntimeError> {
        // 摘要请求禁用工具并跳过重试循环：失败时由 runtime 回退到启发式摘要。
        self.thinking.get_mut().clear();
        self.stream_once(&request, context, &mut |_| {}, false)
    }
}

impl GuiApiClient {
    /// 单次上游请求；由 `stream_with_text_events` 负责失败后的间隔重试。
    #[allow(clippy::too_many_lines)]
    fn stream_once(
        &self,
        request: &ApiRequest,
        context: &RunContext,
        on_text: &mut dyn FnMut(&str),
        enable_tools: bool,
    ) -> Result<Vec<AssistantEvent>, RuntimeError> {
        let (definitions, tool_definition_tokens) = if enable_tools {
            (self.cached_tools.clone(), self.cached_tool_tokens)
        } else {
            (Vec::new(), 0)
        };
        let joined_system_prompt = request.system_prompt.join("\n\n");
        let mut conversation = Session::new();
        conversation.messages.clone_from(&request.messages);
        let mut budget = TokenBudget::from_parts(
            self.context_window,
            &joined_system_prompt,
            &conversation,
            tool_definition_tokens,
            "",
            self.max_tokens as usize,
            1_000,
        );
        if !self.stateful_gateway {
            trim_tool_results(&mut conversation, budget);
            budget.conversation_tokens = runtime::estimate_session_tokens(&conversation);
            compact_request_to_fit(&mut conversation, &mut budget);
        }
        self.emit(UiEvent::Agent(runtime::AgentEvent::ContextBudget {
            used_tokens: budget.required_tokens(),
            context_window: budget.context_window,
            utilization_percent: budget.utilization_percent(),
            needs_compaction: !self.stateful_gateway && budget.needs_compaction(),
        }));

        if !self.stateful_gateway && budget.needs_compaction() {
            return Err(RuntimeError::new(format!("自动压缩后本次请求仍需约 {} tokens，窗口为 {}。请缩短本次输入、精简系统提示或减少启用的工具。", budget.required_tokens(), budget.context_window)));
        }
        let mut message_request = MessageRequest {
            model: self.model.clone(),
            max_tokens: self.max_tokens,
            messages: convert_messages(&conversation.messages),
            system: SystemPrompt::from_sections(&request.system_prompt),
            tool_choice: (!definitions.is_empty()).then_some(ToolChoice::Auto),
            tools: (!definitions.is_empty()).then_some(definitions),
            stream: true,
            metadata: self.request_metadata(context),
        };
        self.runtime.block_on(async {
            let mut stream = self
                .client
                .stream_message_with_context(&message_request, context)
                .await
                .map_err(|error| RuntimeError::new(error.to_string()))?;
            let mut events = Vec::new();
            let mut pending_tool: Option<(String, String, String)> = None;
            let mut saw_stop = false;

            loop {
                if context.is_cancelled() {
                    return Err(RuntimeError::new(if context.is_timed_out() {
                        "请求已超时"
                    } else {
                        "已停止生成"
                    }));
                }
                let stream_result = tokio::select! {
                    result = stream.next_event() => result,
                    () = tokio::time::sleep(std::time::Duration::from_millis(25)) => {
                        if context.is_cancelled() {
                            return Err(RuntimeError::new(if context.is_timed_out() {
                                "请求已超时"
                            } else {
                                "已停止生成"
                            }));
                        }
                        continue;
                    }
                };
                let event = match stream_result {
                    Ok(event) => event,
                    // 还没交付任何正文/工具调用时，SSE 中途损坏可以安全退回一次性请求。
                    Err(_) if !has_payload(&events) => break,
                    Err(error) => return Err(RuntimeError::new(error.to_string())),
                };
                let Some(event) = event else {
                    break;
                };
                let first_event = events.len();
                match event {
                    ApiStreamEvent::MessageStart(start) => {
                        for block in start.message.content {
                            self.handle_block(block, &mut events, &mut pending_tool);
                        }
                    }
                    ApiStreamEvent::ContentBlockStart(start) => {
                        self.handle_block(start.content_block, &mut events, &mut pending_tool);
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
                        ContentBlockDelta::ThinkingDelta { thinking } => {
                            if self.show_thinking && !thinking.is_empty() {
                                self.emit(UiEvent::ThinkingDelta(thinking));
                            }
                        }
                        ContentBlockDelta::SignatureDelta { .. } => {}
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
                for event in &events[first_event..] {
                    if let AssistantEvent::TextDelta(text) = event {
                        on_text(text);
                    }
                }
            }

            if !saw_stop && has_payload(&events) {
                events.push(AssistantEvent::MessageStop);
            }

            if events
                .iter()
                .any(|event| matches!(event, AssistantEvent::MessageStop))
            {
                return Ok(events);
            }

            message_request.stream = false;
            let response = self
                .client
                .send_message_with_context(&message_request, context)
                .await
                .map_err(|error| RuntimeError::new(error.to_string()))?;
            let events = self.response_to_events(response);
            for event in &events {
                if let AssistantEvent::TextDelta(text) = event {
                    on_text(text);
                }
            }
            Ok(events)
        })
    }
}

impl GuiApiClient {
    fn handle_block(
        &self,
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
            OutputContentBlock::Thinking { thinking, .. } => {
                if self.show_thinking && !thinking.is_empty() {
                    self.emit(UiEvent::ThinkingDelta(thinking));
                }
            }
        }
    }

    fn response_to_events(&self, response: MessageResponse) -> Vec<AssistantEvent> {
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
                OutputContentBlock::Thinking { thinking, .. } => {
                    if self.show_thinking && !thinking.is_empty() {
                        self.emit(UiEvent::ThinkingDelta(thinking));
                    }
                }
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

fn compact_request_to_fit(session: &mut Session, budget: &mut TokenBudget) {
    let fixed = budget
        .required_tokens()
        .saturating_sub(budget.conversation_tokens);
    let available = budget.context_window.saturating_sub(fixed);
    for keep in [4, 1] {
        if !budget.needs_compaction() {
            break;
        }
        let result = runtime::compact_session(
            session,
            runtime::CompactionConfig {
                preserve_recent_messages: keep,
                preserve_recent_tokens: available / 2,
                max_estimated_tokens: 0,
            },
        );
        if result.removed_message_count == 0 {
            continue;
        }
        let size = runtime::estimate_session_tokens(&result.compacted_session);
        if size < budget.conversation_tokens {
            session.messages = result.compacted_session.messages;
            budget.conversation_tokens = size;
        }
    }
}

// Trim only the outgoing snapshot. Keep call IDs, error flags and local history intact.
fn trim_tool_results(session: &mut Session, budget: TokenBudget) {
    const MARK: &str = "\n[…Toy 已节选本次模型请求中的工具输出；完整结果保存在本地会话。这不是读取字节上限，无需探测通道。…]\n";
    let target = budget.context_window.saturating_mul(85) / 100;
    let mut excess = budget.required_tokens().saturating_sub(target);
    for block in session
        .messages
        .iter_mut()
        .flat_map(|message| &mut message.blocks)
    {
        if excess == 0 {
            break;
        }
        let ContentBlock::ToolResult { output, .. } = block else {
            continue;
        };
        let original = runtime::estimate_text_tokens(output);
        if original <= runtime::estimate_text_tokens(MARK) + 32 {
            continue;
        }
        // Reserve a readable excerpt even when other messages already fill the window.
        let allowance = original
            .saturating_sub(excess)
            .saturating_sub(runtime::estimate_text_tokens(MARK))
            .max(256);
        if original <= allowance + runtime::estimate_text_tokens(MARK) {
            continue;
        }
        let bounds = |bytes: usize| {
            let mut head = bytes / 2;
            let mut tail = output.len() - bytes.div_ceil(2);
            while !output.is_char_boundary(head) {
                head -= 1;
            }
            while !output.is_char_boundary(tail) {
                tail += 1;
            }
            (head, tail)
        };
        let mut low = 0;
        let mut high = output.len();
        while low < high {
            let mid = low + (high - low).div_ceil(2);
            let (head, tail) = bounds(mid);
            let cost = runtime::estimate_text_tokens(&output[..head])
                + runtime::estimate_text_tokens(&output[tail..]);
            if cost <= allowance {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        let (head, tail) = bounds(low);
        let shortened = format!("{}{MARK}{}", &output[..head], &output[tail..]);
        let saved = original.saturating_sub(runtime::estimate_text_tokens(&shortened));
        if saved > 0 {
            *output = shortened;
            excess = excess.saturating_sub(saved);
        }
    }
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
mod retry_tests {
    use super::{
        is_context_overflow_message, is_gateway_turn_timeout_message,
        is_remote_thread_lost_message, is_transient_error,
    };

    fn error(message: &str) -> runtime::RuntimeError {
        runtime::RuntimeError::new(message)
    }

    #[test]
    fn oversized_history_can_continue_in_same_window() {
        use super::*;
        let mut session = Session::new();
        for _ in 0..8 {
            session
                .messages
                .push(ConversationMessage::user_text("history ".repeat(2400)));
        }
        let latest = ConversationMessage::user_text("继续");
        session.messages.push(latest.clone());
        let mut budget = TokenBudget::from_parts(32768, "system", &session, 2000, "", 4096, 1000);
        assert!(budget.needs_compaction());
        compact_request_to_fit(&mut session, &mut budget);
        assert!(!budget.needs_compaction());
        assert_eq!(session.messages.last(), Some(&latest));
    }

    #[test]
    fn oversized_tool_result_is_trimmed_on_the_outgoing_copy() {
        use super::*;
        let output = format!("开始{}结束", "日志abc".repeat(5000));
        let mut original = Session::new();
        original.messages.push(ConversationMessage::tool_result(
            "id",
            "bash",
            output.clone(),
            false,
        ));
        let budget = TokenBudget::from_parts(14000, "", &original, 2000, "", 4096, 1000);
        let mut snapshot = Session::new();
        snapshot.messages.clone_from(&original.messages);
        trim_tool_results(&mut snapshot, budget);
        let ContentBlock::ToolResult {
            output: excerpt,
            tool_use_id,
            ..
        } = &snapshot.messages[0].blocks[0]
        else {
            panic!()
        };
        assert_eq!(tool_use_id, "id");
        assert!(runtime::estimate_text_tokens(excerpt) >= 256);
        assert!(
            excerpt.starts_with("开始") && excerpt.ends_with("结束") && excerpt.contains("已节选")
        );
        assert!(
            matches!(&original.messages[0].blocks[0], ContentBlock::ToolResult {output: full, ..} if full == &output)
        );
    }

    #[test]
    fn classifies_transient_upstream_errors() {
        assert!(is_transient_error(&error(
            "anthropic api failed after 3 attempts: anthropic api returned 502: {\"error\":\"connection reset\"}"
        )));
        assert!(is_transient_error(&error(
            "anthropic api returned 403 (forbidden): busy"
        )));
        assert!(is_transient_error(&error(
            "anthropic api returned 529: {\"error\":\"overloaded\"}"
        )));
        assert!(is_transient_error(&error(
            "http error: error sending request for url"
        )));
        assert!(!is_transient_error(&error("已停止生成")));
        assert!(!is_transient_error(&error(
            "anthropic api returned 400 Bad Request: invalid request"
        )));
    }

    #[test]
    fn auth_failure_fails_fast_but_proxy_busy_403_still_retries() {
        assert!(!is_transient_error(&error(
            "anthropic api returned 403 (permission_error): invalid api key"
        )));
        assert!(!is_transient_error(&error(
            "anthropic api returned 401 (authentication_error): unauthorized"
        )));
        // 反代用 403 携带繁忙正文表示过载，仍应重试。
        assert!(is_transient_error(&error(
            "anthropic api returned 403 (forbidden): busy"
        )));
    }

    #[test]
    fn incidental_status_number_is_not_transient() {
        assert!(!is_transient_error(&error("request id 403 processed")));
        assert!(!is_transient_error(&error(
            "anthropic api returned 404: not found"
        )));
    }

    #[test]
    fn retry_backoff_is_bounded_and_jittered() {
        use super::*;
        assert_eq!(retry_base_delay(1), STREAM_INITIAL_RETRY_DELAY);
        assert!(retry_base_delay(5) <= STREAM_MAX_RETRY_DELAY);
        let base = retry_base_delay(2);
        for _ in 0..64 {
            let delay = jittered_delay(base);
            assert!(delay >= base / 2 && delay <= base);
        }
    }

    #[test]
    fn context_window_exhaustion_is_not_retried_as_transient() {
        let message = "anthropic api returned 502 Bad Gateway: {\"error\":\"Error running remote compact task: Codex ran out of room in the model's context window. Start a new thread or …\"}";
        assert!(is_context_overflow_message(message));
        assert!(!is_transient_error(&error(message)));
    }

    #[test]
    fn oversized_prompt_is_treated_as_context_overflow() {
        let message = "anthropic api returned 400 Bad Request: {\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"prompt is too long: 213245 tokens > 200000 maximum\"}}";
        assert!(is_context_overflow_message(message));
        assert!(!is_transient_error(&error(message)));
        assert!(is_context_overflow_message(
            "anthropic api returned 413 Payload Too Large: {\"error\":\"too many tokens\"}"
        ));
    }

    #[test]
    fn lost_remote_thread_is_rotatable_not_transient() {
        let message = "anthropic api returned 404 Not Found: {\"error\":\"thread not found\"}";
        assert!(is_remote_thread_lost_message(message));
        assert!(!is_context_overflow_message(message));
        assert!(!is_transient_error(&error(message)));
    }

    #[test]
    fn codex_turn_timeout_is_rotatable_not_transient() {
        let message = "anthropic api returned 502 Bad Gateway: {\"error\":\"Timed out waiting for the Codex turn\"}";
        assert!(is_gateway_turn_timeout_message(message));
        assert!(!is_context_overflow_message(message));
        assert!(!is_transient_error(&error(message)));
    }
}
