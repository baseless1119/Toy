use std::collections::VecDeque;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codex;
use crate::error::ApiError;
use crate::openai::{request_to_openai_with_stream, response_from_openai, OpenAiStreamTranslator};
use crate::sse::SseParser;
use crate::types::{
    ContentBlockDelta, ContentBlockDeltaEvent, ContentBlockStartEvent, ContentBlockStopEvent,
    InputMessage, MessageDelta, MessageDeltaEvent, MessageRequest, MessageResponse,
    MessageStartEvent, MessageStopEvent, OutputContentBlock, StreamEvent, SystemPrompt, ToolChoice,
    ToolDefinition,
};
use runtime::RunContext;

const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const REQUEST_ID_HEADER: &str = "request-id";
const ALT_REQUEST_ID_HEADER: &str = "x-request-id";
const DEFAULT_INITIAL_BACKOFF: Duration = Duration::from_millis(200);
const DEFAULT_MAX_BACKOFF: Duration = Duration::from_secs(2);
const DEFAULT_MAX_RETRIES: u32 = 2;
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(300);
const DEFAULT_TCP_KEEPALIVE: Duration = Duration::from_secs(60);
const MAX_ERROR_BODY_BYTES: usize = 256 * 1024;
const MAX_RETRY_AFTER_SECS: u64 = 60;
const MAX_RETRY_AFTER_SECS_F64: f64 = 60.0;

/// 接口使用的协议。OpenAI 兼容服务会先在本地转换成 Anthropic 结构。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiProtocol {
    /// Anthropic Messages 协议（`POST {base}/v1/messages`）。
    #[default]
    Anthropic,
    /// `OpenAI` Chat Completions 协议（`POST {base}/chat/completions`）。
    OpenAi,
    /// Codex App Server 网关（`POST {base}/v2/context` + `/v2/turn`，上下文指纹协议）。
    CodexAppServer,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AuthSource {
    None,
    ApiKey(String),
    BearerToken(String),
    ApiKeyAndBearer {
        api_key: String,
        bearer_token: String,
    },
}

impl AuthSource {
    pub fn from_env() -> Result<Self, ApiError> {
        let api_key = read_env_non_empty("ANTHROPIC_API_KEY")?;
        let auth_token = read_env_non_empty("ANTHROPIC_AUTH_TOKEN")?;
        match (api_key, auth_token) {
            (Some(api_key), Some(bearer_token)) => Ok(Self::ApiKeyAndBearer {
                api_key,
                bearer_token,
            }),
            (Some(api_key), None) => Ok(Self::ApiKey(api_key)),
            (None, Some(bearer_token)) => Ok(Self::BearerToken(bearer_token)),
            (None, None) => Err(ApiError::MissingApiKey),
        }
    }

    #[must_use]
    pub fn api_key(&self) -> Option<&str> {
        match self {
            Self::ApiKey(api_key) | Self::ApiKeyAndBearer { api_key, .. } => Some(api_key),
            Self::None | Self::BearerToken(_) => None,
        }
    }

    #[must_use]
    pub fn bearer_token(&self) -> Option<&str> {
        match self {
            Self::BearerToken(token)
            | Self::ApiKeyAndBearer {
                bearer_token: token,
                ..
            } => Some(token),
            Self::None | Self::ApiKey(_) => None,
        }
    }

    #[must_use]
    pub fn masked_authorization_header(&self) -> &'static str {
        if self.bearer_token().is_some() {
            "Bearer [REDACTED]"
        } else {
            "<absent>"
        }
    }

    pub fn apply(&self, mut request_builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(api_key) = self.api_key() {
            request_builder = request_builder.header("x-api-key", api_key);
        }
        if let Some(token) = self.bearer_token() {
            request_builder = request_builder.bearer_auth(token);
        }
        request_builder
    }

    /// `OpenAI` 兼容接口统一使用 `Authorization: Bearer <token>`。
    pub fn apply_openai(
        &self,
        request_builder: reqwest::RequestBuilder,
    ) -> reqwest::RequestBuilder {
        match self.bearer_token().or_else(|| self.api_key()) {
            Some(token) => request_builder.bearer_auth(token),
            None => request_builder,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AnthropicClient {
    http: reqwest::Client,
    auth: AuthSource,
    base_url: String,
    max_retries: u32,
    initial_backoff: Duration,
    max_backoff: Duration,
    accept_invalid_certs: bool,
    ca_certificates: Vec<reqwest::Certificate>,
    no_proxy: bool,
    protocol: ApiProtocol,
    user_agent: Option<String>,
}

mod gateway;
mod models;
pub use models::{ModelLimits, ModelProbe};

async fn wait_for_context_cancellation(context: &RunContext) {
    loop {
        if context.is_cancelled() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Borrowed view of `MessageRequest` overriding `stream` without cloning messages or tool schemas.
#[derive(Serialize)]
struct BorrowedMessageRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    messages: &'a [InputMessage],
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<&'a SystemPrompt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<&'a [ToolDefinition]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<&'a ToolChoice>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata: Option<&'a Value>,
}

/// 传输请求体；消息请求在重试循环外一次性序列化，避免重复深拷贝和重复 JSON 编码。
enum ApiCall<'a> {
    MessageBytes(&'a [u8]),
    Gateway(&'a str, &'a Value),
}

impl AnthropicClient {
    #[must_use]
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            http: default_http_client(),
            auth: AuthSource::ApiKey(api_key.into()),
            base_url: DEFAULT_BASE_URL.to_string(),
            max_retries: DEFAULT_MAX_RETRIES,
            initial_backoff: DEFAULT_INITIAL_BACKOFF,
            max_backoff: DEFAULT_MAX_BACKOFF,
            accept_invalid_certs: false,
            ca_certificates: Vec::new(),
            no_proxy: false,
            protocol: ApiProtocol::Anthropic,
            user_agent: None,
        }
    }

    #[must_use]
    pub fn from_auth(auth: AuthSource) -> Self {
        Self {
            http: default_http_client(),
            auth,
            base_url: DEFAULT_BASE_URL.to_string(),
            max_retries: DEFAULT_MAX_RETRIES,
            initial_backoff: DEFAULT_INITIAL_BACKOFF,
            max_backoff: DEFAULT_MAX_BACKOFF,
            accept_invalid_certs: false,
            ca_certificates: Vec::new(),
            no_proxy: false,
            protocol: ApiProtocol::Anthropic,
            user_agent: None,
        }
    }

    pub fn from_env() -> Result<Self, ApiError> {
        Ok(Self::from_auth(AuthSource::from_env()?).with_base_url(read_base_url()))
    }

    #[must_use]
    pub fn with_auth_source(mut self, auth: AuthSource) -> Self {
        self.auth = auth;
        self
    }

    #[must_use]
    pub fn with_auth_token(mut self, auth_token: Option<String>) -> Self {
        match (
            self.auth.api_key().map(ToOwned::to_owned),
            auth_token.filter(|token| !token.is_empty()),
        ) {
            (Some(api_key), Some(bearer_token)) => {
                self.auth = AuthSource::ApiKeyAndBearer {
                    api_key,
                    bearer_token,
                };
            }
            (Some(api_key), None) => {
                self.auth = AuthSource::ApiKey(api_key);
            }
            (None, Some(bearer_token)) => {
                self.auth = AuthSource::BearerToken(bearer_token);
            }
            (None, None) => {
                self.auth = AuthSource::None;
            }
        }
        self
    }

    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// 指定接口协议；默认是 Anthropic Messages。
    #[must_use]
    pub fn with_protocol(mut self, protocol: ApiProtocol) -> Self {
        self.protocol = protocol;
        self
    }

    /// 指定请求的 User-Agent；部分中转站会按 UA 白名单拦截默认客户端。
    #[must_use]
    pub fn with_user_agent(mut self, user_agent: Option<String>) -> Self {
        self.user_agent = user_agent.filter(|value| !value.trim().is_empty());
        self
    }

    /// 跳过 TLS 证书校验，用于自签名证书的私有服务。
    pub fn with_accept_invalid_certs(
        mut self,
        accept_invalid_certs: bool,
    ) -> Result<Self, ApiError> {
        if accept_invalid_certs != self.accept_invalid_certs {
            self.accept_invalid_certs = accept_invalid_certs;
            self.rebuild_http_client()?;
        }
        Ok(self)
    }

    /// 信任额外的 PEM CA 证书（例如本机网关的自签名根证书）。
    pub fn with_ca_certificate_from_path(mut self, path: &Path) -> Result<Self, ApiError> {
        let pem = std::fs::read(path)?;
        let certificates = reqwest::Certificate::from_pem_bundle(&pem)?;
        if certificates.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "CA file contains no PEM certificates",
            )
            .into());
        }
        self.ca_certificates = certificates;
        self.rebuild_http_client()?;
        Ok(self)
    }

    /// Disable all proxies for this API client only, including system proxies.
    pub fn with_no_proxy(mut self, no_proxy: bool) -> Result<Self, ApiError> {
        if no_proxy != self.no_proxy {
            self.no_proxy = no_proxy;
            self.rebuild_http_client()?;
        }
        Ok(self)
    }

    /// Apply proxy, TLS verification, and optional extra CA PEM bundle in a single
    /// `reqwest::Client` build instead of rebuilding once per setter.
    pub fn with_transport(
        mut self,
        no_proxy: bool,
        accept_invalid_certs: bool,
        ca_path: Option<&Path>,
    ) -> Result<Self, ApiError> {
        let certificates = match ca_path {
            Some(path) => {
                let pem = std::fs::read(path)?;
                let certs = reqwest::Certificate::from_pem_bundle(&pem)?;
                if certs.is_empty() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "CA file contains no PEM certificates",
                    )
                    .into());
                }
                certs
            }
            None => Vec::new(),
        };
        let needs_custom = no_proxy || accept_invalid_certs || !certificates.is_empty();
        self.no_proxy = no_proxy;
        self.accept_invalid_certs = accept_invalid_certs;
        self.ca_certificates = certificates;
        if needs_custom {
            self.rebuild_http_client()?;
        } else {
            self.http = default_http_client();
        }
        Ok(self)
    }

    fn rebuild_http_client(&mut self) -> Result<(), ApiError> {
        let mut builder = reqwest::Client::builder()
            .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
            .read_timeout(DEFAULT_READ_TIMEOUT)
            .tcp_keepalive(DEFAULT_TCP_KEEPALIVE);
        if self.no_proxy {
            builder = builder.no_proxy();
        }
        if self.accept_invalid_certs {
            builder = builder.danger_accept_invalid_certs(true);
        }
        for certificate in &self.ca_certificates {
            builder = builder.add_root_certificate(certificate.clone());
        }
        self.http = builder.build()?;
        Ok(())
    }

    #[must_use]
    pub fn with_retry_policy(
        mut self,
        max_retries: u32,
        initial_backoff: Duration,
        max_backoff: Duration,
    ) -> Self {
        self.max_retries = max_retries;
        self.initial_backoff = initial_backoff;
        self.max_backoff = max_backoff;
        self
    }

    #[must_use]
    pub fn auth_source(&self) -> &AuthSource {
        &self.auth
    }

    #[must_use]
    pub fn protocol(&self) -> ApiProtocol {
        self.protocol
    }

    fn serialize_message_body(
        &self,
        request: &MessageRequest,
        stream: bool,
    ) -> Result<Vec<u8>, ApiError> {
        match self.protocol {
            ApiProtocol::Anthropic => {
                let borrowed = BorrowedMessageRequest {
                    model: &request.model,
                    max_tokens: request.max_tokens,
                    messages: &request.messages,
                    system: request.system.as_ref(),
                    tools: request.tools.as_deref(),
                    tool_choice: request.tool_choice.as_ref(),
                    stream,
                    metadata: request.metadata.as_ref(),
                };
                serde_json::to_vec(&borrowed).map_err(ApiError::from)
            }
            ApiProtocol::OpenAi => {
                let openai = request_to_openai_with_stream(request, stream);
                serde_json::to_vec(&openai).map_err(ApiError::from)
            }
            ApiProtocol::CodexAppServer => Err(ApiError::Gateway(
                "codex gateway uses the /v2/context and /v2/turn endpoints".to_string(),
            )),
        }
    }

    pub async fn send_message(
        &self,
        request: &MessageRequest,
    ) -> Result<MessageResponse, ApiError> {
        if self.protocol == ApiProtocol::CodexAppServer {
            return Err(ApiError::Gateway(
                "codex gateway requires a run context with a session id".to_string(),
            ));
        }
        let body = self.serialize_message_body(request, false)?;
        let response = self
            .send_with_retry(ApiCall::MessageBytes(&body), None)
            .await?;
        let request_id = request_id_from_headers(response.headers());
        let mut response = match self.protocol {
            ApiProtocol::Anthropic | ApiProtocol::CodexAppServer => response
                .json::<MessageResponse>()
                .await
                .map_err(ApiError::from)?,
            ApiProtocol::OpenAi => {
                let value = response.json::<Value>().await.map_err(ApiError::from)?;
                response_from_openai(&value)
            }
        };
        if response.request_id.is_none() {
            response.request_id = request_id;
        }
        Ok(response)
    }

    pub async fn send_message_with_context(
        &self,
        request: &MessageRequest,
        context: &RunContext,
    ) -> Result<MessageResponse, ApiError> {
        if self.protocol == ApiProtocol::CodexAppServer {
            return self.guarded_gateway_turn(request, context).await;
        }
        let body = self.serialize_message_body(request, false)?;
        let response = self
            .send_with_retry(ApiCall::MessageBytes(&body), Some(context))
            .await?;
        let request_id = request_id_from_headers(response.headers());
        let mut response = match self.protocol {
            ApiProtocol::Anthropic | ApiProtocol::CodexAppServer => response
                .json::<MessageResponse>()
                .await
                .map_err(ApiError::from)?,
            ApiProtocol::OpenAi => {
                response_from_openai(&response.json::<Value>().await.map_err(ApiError::from)?)
            }
        };
        if response.request_id.is_none() {
            response.request_id = request_id;
        }
        Ok(response)
    }

    pub async fn stream_message(
        &self,
        request: &MessageRequest,
    ) -> Result<MessageStream, ApiError> {
        if self.protocol == ApiProtocol::CodexAppServer {
            return Err(ApiError::Gateway(
                "codex gateway requires stream_message_with_context".to_string(),
            ));
        }
        let body = self.serialize_message_body(request, true)?;
        let response = self
            .send_with_retry(ApiCall::MessageBytes(&body), None)
            .await?;
        Ok(MessageStream {
            request_id: request_id_from_headers(response.headers()),
            response: Some(response),
            parser: SseParser::new(),
            pending: VecDeque::new(),
            done: false,
            openai: (self.protocol == ApiProtocol::OpenAi).then(OpenAiStreamTranslator::default),
        })
    }

    async fn send_with_retry(
        &self,
        call: ApiCall<'_>,
        context: Option<&RunContext>,
    ) -> Result<reqwest::Response, ApiError> {
        let mut attempts = 0;
        let mut last_error: Option<ApiError>;

        loop {
            attempts += 1;
            let request_result = if let Some(context) = context {
                tokio::select! {
                    result = self.send_raw_request(&call) => result,
                    () = wait_for_context_cancellation(context) => {
                        return Err(ApiError::Auth(String::from(
                            if context.is_timed_out() { "request timed out" } else { "request cancelled" },
                        )));
                    }
                }
            } else {
                self.send_raw_request(&call).await
            };
            let mut retry_after_hint = None;
            match request_result {
                Ok(response) => match expect_success_with_retry_after(response).await {
                    Ok(response) => return Ok(response),
                    Err((error, retry_after))
                        if error.is_retryable() && attempts <= self.max_retries + 1 =>
                    {
                        last_error = Some(error);
                        retry_after_hint = retry_after;
                    }
                    Err((error, _)) => return Err(error),
                },
                Err(error) if error.is_retryable() && attempts <= self.max_retries + 1 => {
                    last_error = Some(error);
                }
                Err(error) => return Err(error),
            }

            if attempts > self.max_retries {
                break;
            }

            let backoff = self.retry_delay_for_attempt(attempts, retry_after_hint)?;
            if let Some(context) = context {
                tokio::select! {
                    () = tokio::time::sleep(backoff) => {}
                    () = wait_for_context_cancellation(context) => {
                        return Err(ApiError::Auth(String::from(
                            if context.is_timed_out() { "request timed out" } else { "request cancelled" },
                        )));
                    }
                }
            } else {
                tokio::time::sleep(backoff).await;
            }
        }

        Err(ApiError::RetriesExhausted {
            attempts,
            last_error: Box::new(last_error.expect("retry loop must capture an error")),
        })
    }

    pub async fn stream_message_with_context(
        &self,
        request: &MessageRequest,
        context: &RunContext,
    ) -> Result<MessageStream, ApiError> {
        if self.protocol == ApiProtocol::CodexAppServer {
            let response = self.guarded_gateway_turn(request, context).await?;
            return Ok(MessageStream::from_response(response));
        }
        let body = self.serialize_message_body(request, true)?;
        let response = self
            .send_with_retry(ApiCall::MessageBytes(&body), Some(context))
            .await?;
        Ok(MessageStream {
            request_id: request_id_from_headers(response.headers()),
            response: Some(response),
            parser: SseParser::new(),
            pending: VecDeque::new(),
            done: false,
            openai: (self.protocol == ApiProtocol::OpenAi).then(OpenAiStreamTranslator::default),
        })
    }

    /// 低层 Codex 网关接口，不自动重试；调用者负责远端会话的生命周期。
    ///
    /// 先提交整段对话指纹到 `/v2/context`：命中缓存时直接复用上一轮结果，
    /// 否则只把未提交的消息后缀发送到 `/v2/turn`。同一轮重试沿用相同
    /// `requestId`，因此失败后重试不会重复执行已提交的轮次。
    pub async fn gateway_turn(
        &self,
        session_id: &str,
        request: &MessageRequest,
        context: Option<&RunContext>,
    ) -> Result<MessageResponse, ApiError> {
        let prepared = codex::prepare(session_id, request)?;
        self.gateway_turn_prepared(session_id, &prepared, context)
            .await
    }

    async fn gateway_turn_prepared(
        &self,
        session_id: &str,
        prepared: &codex::Prepared,
        context: Option<&RunContext>,
    ) -> Result<MessageResponse, ApiError> {
        let operation = async {
            let plan = codex::parse_context_plan(
                self.post_gateway("/v2/context", &prepared.context_body(session_id))
                    .await?,
            )?;
            let value = if let Some(cached) = &plan.cached {
                cached.clone()
            } else {
                let body = prepared.turn_body(session_id, &plan)?;
                self.post_gateway("/v2/turn", &body).await?
            };
            codex::response_from_turn(value, prepared.model(), session_id)
        };
        if let Some(context) = context {
            tokio::select! {
                biased;
                () = wait_for_context_cancellation(context) => Err(ApiError::Gateway(
                    "request cancelled or timed out; remote outcome is unknown".to_string(),
                )),
                result = operation => result,
            }
        } else {
            operation.await
        }
    }

    async fn post_gateway(&self, path: &str, body: &Value) -> Result<Value, ApiError> {
        let response = self.send_raw_request(&ApiCall::Gateway(path, body)).await?;
        let response = expect_success(response).await?;
        Ok(response.json::<Value>().await?)
    }

    async fn send_raw_request(&self, call: &ApiCall<'_>) -> Result<reqwest::Response, ApiError> {
        let base_url = self.base_url.trim_end_matches('/');
        match call {
            ApiCall::MessageBytes(body) => {
                let request_builder = match self.protocol {
                    ApiProtocol::Anthropic => {
                        let request_url = format!("{base_url}/v1/messages");
                        let builder = self
                            .auth
                            .apply(
                                self.http
                                    .post(&request_url)
                                    .header("anthropic-version", ANTHROPIC_VERSION)
                                    .header("content-type", "application/json"),
                            )
                            .body((*body).to_vec());
                        match &self.user_agent {
                            Some(user_agent) => builder.header("user-agent", user_agent),
                            None => builder,
                        }
                    }
                    ApiProtocol::OpenAi => {
                        let request_url = format!("{base_url}/chat/completions");
                        let builder = self
                            .auth
                            .apply_openai(
                                self.http
                                    .post(&request_url)
                                    .header("content-type", "application/json"),
                            )
                            .body((*body).to_vec());
                        match &self.user_agent {
                            Some(user_agent) => builder.header("user-agent", user_agent),
                            None => builder,
                        }
                    }
                    ApiProtocol::CodexAppServer => {
                        return Err(ApiError::Gateway(
                            "codex gateway uses the /v2/context and /v2/turn endpoints".to_string(),
                        ));
                    }
                };
                request_builder.send().await.map_err(ApiError::from)
            }
            ApiCall::Gateway(path, body) => {
                let request_url = format!("{base_url}{path}");
                let builder = self
                    .auth
                    .apply_openai(
                        self.http
                            .post(&request_url)
                            .header("content-type", "application/json"),
                    )
                    .json(body);
                let builder = match &self.user_agent {
                    Some(user_agent) => builder.header("user-agent", user_agent),
                    None => builder,
                };
                builder.send().await.map_err(ApiError::from)
            }
        }
    }

    fn retry_delay_for_attempt(
        &self,
        attempt: u32,
        retry_after: Option<Duration>,
    ) -> Result<Duration, ApiError> {
        let backoff = self.backoff_for_attempt(attempt)?;
        Ok(retry_after.map_or(backoff, |hint| hint.max(backoff).min(self.max_backoff)))
    }

    fn backoff_for_attempt(&self, attempt: u32) -> Result<Duration, ApiError> {
        let Some(multiplier) = 1_u32.checked_shl(attempt.saturating_sub(1)) else {
            return Err(ApiError::BackoffOverflow {
                attempt,
                base_delay: self.initial_backoff,
            });
        };
        Ok(self
            .initial_backoff
            .checked_mul(multiplier)
            .map_or(self.max_backoff, |delay| delay.min(self.max_backoff)))
    }
}

fn default_http_client() -> reqwest::Client {
    static DEFAULT_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    DEFAULT_CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
                .read_timeout(DEFAULT_READ_TIMEOUT)
                .tcp_keepalive(DEFAULT_TCP_KEEPALIVE)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new())
        })
        .clone()
}

fn read_env_non_empty(key: &str) -> Result<Option<String>, ApiError> {
    match std::env::var(key) {
        Ok(value) if !value.is_empty() => Ok(Some(value)),
        Ok(_) | Err(std::env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(ApiError::from(error)),
    }
}

#[cfg(test)]
fn read_api_key() -> Result<String, ApiError> {
    let auth = AuthSource::from_env()?;
    auth.api_key()
        .or_else(|| auth.bearer_token())
        .map(ToOwned::to_owned)
        .ok_or(ApiError::MissingApiKey)
}

#[cfg(test)]
fn read_auth_token() -> Option<String> {
    read_env_non_empty("ANTHROPIC_AUTH_TOKEN")
        .ok()
        .and_then(std::convert::identity)
}

#[must_use]
pub fn read_base_url() -> String {
    std::env::var("ANTHROPIC_BASE_URL").unwrap_or_else(|_| DEFAULT_BASE_URL.to_string())
}

fn request_id_from_headers(headers: &reqwest::header::HeaderMap) -> Option<String> {
    headers
        .get(REQUEST_ID_HEADER)
        .or_else(|| headers.get(ALT_REQUEST_ID_HEADER))
        .and_then(|value| value.to_str().ok())
        .map(ToOwned::to_owned)
}

#[derive(Debug)]
pub struct MessageStream {
    request_id: Option<String>,
    response: Option<reqwest::Response>,
    parser: SseParser,
    pending: VecDeque<StreamEvent>,
    done: bool,
    /// `OpenAI` 协议下用于把分片翻译成 Anthropic 事件。
    openai: Option<OpenAiStreamTranslator>,
}

impl MessageStream {
    #[must_use]
    pub fn request_id(&self) -> Option<&str> {
        self.request_id.as_deref()
    }

    /// 把一次性完整响应包装成 Anthropic 风格的事件流。
    fn from_response(response: MessageResponse) -> Self {
        let request_id = response.request_id.clone();
        Self {
            request_id,
            response: None,
            parser: SseParser::new(),
            pending: synthetic_events(response).into(),
            done: true,
            openai: None,
        }
    }

    #[allow(clippy::single_match_else)]
    pub async fn next_event(&mut self) -> Result<Option<StreamEvent>, ApiError> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                return Ok(Some(event));
            }

            if self.done {
                if self.openai.is_none() {
                    let remaining = self.parser.finish()?;
                    self.pending.extend(remaining);
                }
                if let Some(event) = self.pending.pop_front() {
                    return Ok(Some(event));
                }
                return Ok(None);
            }

            let Some(response) = self.response.as_mut() else {
                self.done = true;
                continue;
            };
            match response.chunk().await? {
                Some(chunk) => {
                    if let Some(translator) = self.openai.as_mut() {
                        let pending = &mut self.pending;
                        self.parser.push_frames_with(&chunk, |frame| {
                            pending.extend(translator.push(frame)?);
                            Ok(())
                        })?;
                    } else {
                        self.parser.push_into(&chunk, &mut self.pending)?;
                    }
                }
                None => {
                    self.done = true;
                    if let Some(translator) = self.openai.as_mut() {
                        let frames = self.parser.take_remaining_frames();
                        for frame in frames {
                            self.pending.extend(translator.push(&frame)?);
                        }
                        self.pending.extend(translator.finish());
                    }
                }
            }
        }
    }
}

/// 将完整响应展开为标准的 Anthropic 流事件序列，供只解析 SSE 的宿主复用。
fn synthetic_events(mut response: MessageResponse) -> Vec<StreamEvent> {
    let content = std::mem::take(&mut response.content);
    let stop_reason = response.stop_reason.clone();
    let stop_sequence = response.stop_sequence.clone();
    let usage = response.usage.clone();
    let mut events = Vec::with_capacity(content.len() * 3 + 3);
    events.push(StreamEvent::MessageStart(MessageStartEvent {
        message: response,
    }));

    for (index, block) in content.into_iter().enumerate() {
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        match block {
            OutputContentBlock::Text { text } => {
                events.push(StreamEvent::ContentBlockStart(ContentBlockStartEvent {
                    index,
                    content_block: OutputContentBlock::Text {
                        text: String::new(),
                    },
                }));
                events.push(StreamEvent::ContentBlockDelta(ContentBlockDeltaEvent {
                    index,
                    delta: ContentBlockDelta::TextDelta { text },
                }));
            }
            OutputContentBlock::ToolUse { id, name, input } => {
                events.push(StreamEvent::ContentBlockStart(ContentBlockStartEvent {
                    index,
                    content_block: OutputContentBlock::ToolUse {
                        id,
                        name,
                        input: serde_json::json!({}),
                    },
                }));
                events.push(StreamEvent::ContentBlockDelta(ContentBlockDeltaEvent {
                    index,
                    delta: ContentBlockDelta::InputJsonDelta {
                        partial_json: if input.is_null() {
                            "{}".to_string()
                        } else {
                            input.to_string()
                        },
                    },
                }));
            }
            OutputContentBlock::Thinking {
                thinking,
                signature,
            } => {
                events.push(StreamEvent::ContentBlockStart(ContentBlockStartEvent {
                    index,
                    content_block: OutputContentBlock::Thinking {
                        thinking: String::new(),
                        signature: None,
                    },
                }));
                if !thinking.is_empty() {
                    events.push(StreamEvent::ContentBlockDelta(ContentBlockDeltaEvent {
                        index,
                        delta: ContentBlockDelta::ThinkingDelta { thinking },
                    }));
                }
                if let Some(signature) = signature {
                    events.push(StreamEvent::ContentBlockDelta(ContentBlockDeltaEvent {
                        index,
                        delta: ContentBlockDelta::SignatureDelta { signature },
                    }));
                }
            }
        }
        events.push(StreamEvent::ContentBlockStop(ContentBlockStopEvent {
            index,
        }));
    }

    events.push(StreamEvent::MessageDelta(MessageDeltaEvent {
        delta: MessageDelta {
            stop_reason,
            stop_sequence,
        },
        usage,
    }));
    events.push(StreamEvent::MessageStop(MessageStopEvent {}));
    events
}

async fn expect_success(response: reqwest::Response) -> Result<reqwest::Response, ApiError> {
    expect_success_with_retry_after(response)
        .await
        .map_err(|(error, _)| error)
}

async fn expect_success_with_retry_after(
    mut response: reqwest::Response,
) -> Result<reqwest::Response, (ApiError, Option<Duration>)> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }

    let retry_after = retry_after_from_headers(response.headers());
    let mut raw_body = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        let remaining = MAX_ERROR_BODY_BYTES.saturating_sub(raw_body.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        raw_body.extend_from_slice(&chunk[..take]);
    }
    let body = String::from_utf8_lossy(&raw_body).into_owned();
    let parsed_error = serde_json::from_str::<AnthropicErrorEnvelope>(&body).ok();
    // 上下文窗口耗尽、Codex 本轮等待超时都属于"线程状态已不可信"：
    // 同一请求重试不会成功，必须由调用方压缩历史或重建远端线程。
    let retryable = crate::classify::is_retryable_status_code(status.as_u16())
        && !crate::classify::is_context_overflow_message(&body)
        && !crate::classify::is_gateway_turn_timeout_message(&body);

    Err((
        ApiError::Api {
            status,
            error_type: parsed_error
                .as_ref()
                .map(|error| error.error.error_type.clone()),
            message: parsed_error
                .as_ref()
                .map(|error| error.error.message.clone()),
            body,
            retryable,
        },
        retry_after,
    ))
}

fn retry_after_from_headers(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let raw = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    retry_after_from_value(raw, std::time::SystemTime::now())
}

fn retry_after_from_value(raw: &str, now: std::time::SystemTime) -> Option<Duration> {
    let raw = raw.trim();
    if let Ok(seconds) = raw.parse::<u64>() {
        return Some(Duration::from_secs(seconds.min(MAX_RETRY_AFTER_SECS)));
    }
    if let Ok(seconds) = raw.parse::<f64>() {
        if seconds.is_finite() && seconds >= 0.0 {
            return Some(Duration::from_secs_f64(
                seconds.min(MAX_RETRY_AFTER_SECS_F64),
            ));
        }
    }
    let target_unix = parse_http_date_unix(raw)?;
    let now_unix = now
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_secs()).ok())?;
    let delta = target_unix.saturating_sub(now_unix);
    if delta <= 0 {
        return Some(Duration::ZERO);
    }
    let seconds = u64::try_from(delta).unwrap_or(MAX_RETRY_AFTER_SECS);
    Some(Duration::from_secs(seconds.min(MAX_RETRY_AFTER_SECS)))
}

/// Parses RFC 7231 HTTP-date (`IMF-fixdate`, `RFC 850`, and `asctime`) into UTC Unix seconds.
fn parse_http_date_unix(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    // IMF-fixdate: "Sun, 06 Nov 1994 08:49:37 GMT"
    // RFC 850:     "Sunday, 06-Nov-94 08:49:37 GMT"
    if let Some((_, rest)) = trimmed.split_once(',') {
        let mut parts = rest.split_whitespace();
        let date_or_day = parts.next()?;
        if date_or_day.contains('-') {
            let mut date_parts = date_or_day.split('-');
            let day: u32 = date_parts.next()?.parse().ok()?;
            let month = parse_http_month(date_parts.next()?)?;
            let yy: i64 = date_parts.next()?.parse().ok()?;
            if date_parts.next().is_some() || !(0..=99).contains(&yy) {
                return None;
            }
            let year = if yy >= 70 { 1900 + yy } else { 2000 + yy };
            let (hour, min, sec) = parse_hms(parts.next()?)?;
            if parts.next()? != "GMT" || parts.next().is_some() {
                return None;
            }
            return utc_unix_seconds(year, month, day, hour, min, sec);
        }
        let day: u32 = date_or_day.parse().ok()?;
        let month = parse_http_month(parts.next()?)?;
        let year: i64 = parts.next()?.parse().ok()?;
        let (hour, min, sec) = parse_hms(parts.next()?)?;
        if parts.next()? != "GMT" || parts.next().is_some() {
            return None;
        }
        return utc_unix_seconds(year, month, day, hour, min, sec);
    }

    // ANSI C asctime: "Sun Nov  6 08:49:37 1994"
    let mut parts = trimmed.split_whitespace();
    let _weekday = parts.next()?;
    let month = parse_http_month(parts.next()?)?;
    let day: u32 = parts.next()?.parse().ok()?;
    let (hour, min, sec) = parse_hms(parts.next()?)?;
    let year: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    utc_unix_seconds(year, month, day, hour, min, sec)
}

fn parse_http_month(token: &str) -> Option<u32> {
    match token {
        "Jan" => Some(1),
        "Feb" => Some(2),
        "Mar" => Some(3),
        "Apr" => Some(4),
        "May" => Some(5),
        "Jun" => Some(6),
        "Jul" => Some(7),
        "Aug" => Some(8),
        "Sep" => Some(9),
        "Oct" => Some(10),
        "Nov" => Some(11),
        "Dec" => Some(12),
        _ => None,
    }
}

fn parse_hms(token: &str) -> Option<(u32, u32, u32)> {
    let mut parts = token.split(':');
    let hour: u32 = parts.next()?.parse().ok()?;
    let min: u32 = parts.next()?.parse().ok()?;
    let sec: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || hour > 23 || min > 59 || sec > 59 {
        return None;
    }
    Some((hour, min, sec))
}

/// Howard Hinnant civil-from-days inverse: UTC calendar date to Unix epoch seconds.
fn utc_unix_seconds(year: i64, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || year < 1970 {
        return None;
    }
    let is_leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap => 29,
        2 => 28,
        _ => return None,
    };
    if day == 0 || day > max_day {
        return None;
    }
    let adjusted_year = year - i64::from(month <= 2);
    let era = adjusted_year.div_euclid(400);
    let yoe = adjusted_year - era * 400;
    let mp = i64::from(month) + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let total_secs = days
        .checked_mul(86_400)?
        .checked_add(i64::from(hour) * 3_600 + i64::from(min) * 60 + i64::from(sec))?;
    Some(total_secs)
}

#[derive(Debug, Deserialize)]
struct AnthropicErrorEnvelope {
    error: AnthropicErrorBody,
}

#[derive(Debug, Deserialize)]
struct AnthropicErrorBody {
    #[serde(rename = "type")]
    error_type: String,
    message: String,
}

#[cfg(test)]
mod tests {
    use super::{ALT_REQUEST_ID_HEADER, REQUEST_ID_HEADER};
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    use crate::client::{AnthropicClient, AuthSource};
    use crate::types::{ContentBlockDelta, MessageRequest};

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .expect("env lock")
    }

    #[test]
    fn read_api_key_requires_presence() {
        let _guard = env_lock();
        std::env::remove_var("ANTHROPIC_AUTH_TOKEN");
        std::env::remove_var("ANTHROPIC_API_KEY");
        std::env::remove_var("TOY_CONFIG_HOME");
        let error = super::read_api_key().expect_err("missing key should error");
        assert!(matches!(error, crate::error::ApiError::MissingApiKey));
    }

    #[test]
    fn read_api_key_requires_non_empty_value() {
        let _guard = env_lock();
        std::env::set_var("ANTHROPIC_AUTH_TOKEN", "");
        std::env::remove_var("ANTHROPIC_API_KEY");
        let error = super::read_api_key().expect_err("empty key should error");
        assert!(matches!(error, crate::error::ApiError::MissingApiKey));
        std::env::remove_var("ANTHROPIC_AUTH_TOKEN");
    }

    #[test]
    fn read_api_key_prefers_api_key_env() {
        let _guard = env_lock();
        std::env::set_var("ANTHROPIC_AUTH_TOKEN", "auth-token");
        std::env::set_var("ANTHROPIC_API_KEY", "legacy-key");
        assert_eq!(
            super::read_api_key().expect("api key should load"),
            "legacy-key"
        );
        std::env::remove_var("ANTHROPIC_AUTH_TOKEN");
        std::env::remove_var("ANTHROPIC_API_KEY");
    }

    #[test]
    fn read_auth_token_reads_auth_token_env() {
        let _guard = env_lock();
        std::env::set_var("ANTHROPIC_AUTH_TOKEN", "auth-token");
        assert_eq!(super::read_auth_token().as_deref(), Some("auth-token"));
        std::env::remove_var("ANTHROPIC_AUTH_TOKEN");
    }

    #[test]
    fn auth_source_from_env_combines_api_key_and_bearer_token() {
        let _guard = env_lock();
        std::env::set_var("ANTHROPIC_AUTH_TOKEN", "auth-token");
        std::env::set_var("ANTHROPIC_API_KEY", "legacy-key");
        let auth = AuthSource::from_env().expect("env auth");
        assert_eq!(auth.api_key(), Some("legacy-key"));
        assert_eq!(auth.bearer_token(), Some("auth-token"));
        std::env::remove_var("ANTHROPIC_AUTH_TOKEN");
        std::env::remove_var("ANTHROPIC_API_KEY");
    }

    #[test]
    fn message_request_stream_helper_sets_stream_true() {
        let request = MessageRequest {
            model: "claude-opus-4-6".to_string(),
            max_tokens: 64,
            messages: vec![],
            system: None,
            tools: None,
            tool_choice: None,
            stream: false,
            metadata: None,
        };

        assert!(request.with_streaming().stream);
    }

    #[test]
    fn backoff_doubles_until_maximum() {
        let client = AnthropicClient::new("test-key").with_retry_policy(
            3,
            Duration::from_millis(10),
            Duration::from_millis(25),
        );
        assert_eq!(
            client.backoff_for_attempt(1).expect("attempt 1"),
            Duration::from_millis(10)
        );
        assert_eq!(
            client.backoff_for_attempt(2).expect("attempt 2"),
            Duration::from_millis(20)
        );
        assert_eq!(
            client.backoff_for_attempt(3).expect("attempt 3"),
            Duration::from_millis(25)
        );
    }

    #[test]
    fn retry_after_header_parses_seconds_and_respects_max_backoff() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::RETRY_AFTER,
            "3".parse().expect("valid header"),
        );
        assert_eq!(
            super::retry_after_from_headers(&headers),
            Some(Duration::from_secs(3))
        );

        headers.insert(
            reqwest::header::RETRY_AFTER,
            "1.5".parse().expect("valid header"),
        );
        assert_eq!(
            super::retry_after_from_headers(&headers),
            Some(Duration::from_millis(1500))
        );

        headers.insert(
            reqwest::header::RETRY_AFTER,
            "999".parse().expect("valid header"),
        );
        assert_eq!(
            super::retry_after_from_headers(&headers),
            Some(Duration::from_secs(60))
        );

        let client = AnthropicClient::new("test-key").with_retry_policy(
            3,
            Duration::from_millis(200),
            Duration::from_secs(5),
        );
        assert_eq!(
            client
                .retry_delay_for_attempt(1, Some(Duration::from_secs(3)))
                .expect("retry delay"),
            Duration::from_secs(3)
        );
        assert_eq!(
            client
                .retry_delay_for_attempt(1, Some(Duration::from_secs(10)))
                .expect("clamped delay"),
            Duration::from_secs(5)
        );
        assert_eq!(
            client
                .retry_delay_for_attempt(1, Some(Duration::from_millis(50)))
                .expect("floor backoff"),
            Duration::from_millis(200)
        );
    }

    #[test]
    fn retry_after_parses_rfc7231_http_dates() {
        // 1994-11-06T08:49:37Z == 784_111_777
        let now = std::time::UNIX_EPOCH + Duration::from_secs(784_111_765);
        for raw in [
            "Sun, 06 Nov 1994 08:49:37 GMT",
            "Sunday, 06-Nov-94 08:49:37 GMT",
            "Sun Nov  6 08:49:37 1994",
        ] {
            assert_eq!(
                super::retry_after_from_value(raw, now),
                Some(Duration::from_secs(12)),
                "header={raw}"
            );
        }
        let later = std::time::UNIX_EPOCH + Duration::from_secs(784_111_801);
        assert_eq!(
            super::retry_after_from_value("Sun, 06 Nov 1994 08:49:37 GMT", later),
            Some(Duration::ZERO)
        );
        let earlier = std::time::UNIX_EPOCH + Duration::from_secs(784_111_000);
        assert_eq!(
            super::retry_after_from_value("Sun, 06 Nov 1994 08:49:37 GMT", earlier),
            Some(Duration::from_secs(60))
        );
        assert_eq!(super::retry_after_from_value("not-a-date", now), None);
        assert_eq!(
            super::retry_after_from_value("Tue, 29 Feb 2023 00:00:00 GMT", now),
            None
        );
    }

    #[test]
    fn retryable_statuses_are_detected() {
        assert!(crate::classify::is_retryable_status_code(
            reqwest::StatusCode::TOO_MANY_REQUESTS.as_u16()
        ));
        assert!(crate::classify::is_retryable_status_code(
            reqwest::StatusCode::INTERNAL_SERVER_ERROR.as_u16()
        ));
        // Anthropic 用 529 表示 overloaded。
        assert!(crate::classify::is_retryable_status_code(529));
        assert!(!crate::classify::is_retryable_status_code(
            reqwest::StatusCode::UNAUTHORIZED.as_u16()
        ));
    }

    #[test]
    fn context_window_exhaustion_is_terminal_despite_502() {
        assert!(crate::classify::is_context_overflow_message(
            "{\"error\":\"Error running remote compact task: Codex ran out of room in the model's context window. Start a new thread.\"}"
        ));
        assert!(crate::classify::is_context_overflow_message(
            "{\"type\":\"error\",\"error\":{\"type\":\"invalid_request_error\",\"message\":\"prompt is too long: 213245 tokens > 200000 maximum\"}}"
        ));
        assert!(crate::classify::is_context_overflow_message(
            "{\"error\":{\"message\":\"context_length_exceeded\"}}"
        ));
        assert!(!crate::classify::is_context_overflow_message(
            "{\"error\":\"busy\"}"
        ));
    }

    #[test]
    fn codex_turn_timeout_is_terminal_for_thread_continuity() {
        assert!(crate::classify::is_gateway_turn_timeout_message(
            "{\"error\":\"Timed out waiting for the Codex turn\"}"
        ));
        assert!(!crate::classify::is_gateway_turn_timeout_message(
            "{\"error\":\"busy\"}"
        ));
    }

    #[test]
    fn tool_delta_variant_round_trips() {
        let delta = ContentBlockDelta::InputJsonDelta {
            partial_json: "{\"city\":\"Paris\"}".to_string(),
        };
        let encoded = serde_json::to_string(&delta).expect("delta should serialize");
        let decoded: ContentBlockDelta =
            serde_json::from_str(&encoded).expect("delta should deserialize");
        assert_eq!(decoded, delta);
    }

    #[test]
    fn request_id_uses_primary_or_fallback_header() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(REQUEST_ID_HEADER, "req_primary".parse().expect("header"));
        assert_eq!(
            super::request_id_from_headers(&headers).as_deref(),
            Some("req_primary")
        );

        headers.clear();
        headers.insert(
            ALT_REQUEST_ID_HEADER,
            "req_fallback".parse().expect("header"),
        );
        assert_eq!(
            super::request_id_from_headers(&headers).as_deref(),
            Some("req_fallback")
        );
    }

    #[test]
    fn auth_source_applies_headers() {
        let auth = AuthSource::ApiKeyAndBearer {
            api_key: "test-key".to_string(),
            bearer_token: "proxy-token".to_string(),
        };
        let request = auth
            .apply(reqwest::Client::new().post("https://example.test"))
            .build()
            .expect("request build");
        let headers = request.headers();
        assert_eq!(
            headers.get("x-api-key").and_then(|v| v.to_str().ok()),
            Some("test-key")
        );
        assert_eq!(
            headers.get("authorization").and_then(|v| v.to_str().ok()),
            Some("Bearer proxy-token")
        );
    }
}
