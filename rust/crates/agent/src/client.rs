use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{error::AgentError, message::ChatMessage};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);

/// `OpenAI` 兼容的 `chat completions` 客户端。
///
/// 只负责发请求与取回 HTTP 状态/报文，不含任何兼容逻辑。
#[derive(Debug, Clone)]
pub struct ChatClient {
    http: reqwest::blocking::Client,
    base_url: String,
    api_key: String,
}

#[derive(Debug, Clone)]
pub struct RawResponse {
    pub status: u16,
    pub body: String,
}

impl ChatClient {
    #[must_use]
    pub fn new(base_url: impl Into<String>, api_key: impl Into<String>) -> Self {
        // 本地自用场景下避免网络异常导致进程无限等待。
        let http = reqwest::blocking::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new());
        Self {
            http,
            base_url: base_url.into(),
            api_key: api_key.into(),
        }
    }

    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn send(
        &self,
        model: &str,
        messages: &[ChatMessage],
        max_tokens: u32,
    ) -> Result<RawResponse, AgentError> {
        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let payload = CompletionRequest {
            model,
            messages,
            max_tokens,
            stream: false,
        };
        let response = self
            .http
            .post(&url)
            .bearer_auth(&self.api_key)
            .json(&payload)
            .send()?;
        let status = response.status().as_u16();
        let body = response.text()?;
        Ok(RawResponse { status, body })
    }
}

#[derive(Serialize)]
struct CompletionRequest<'a> {
    model: &'a str,
    messages: &'a [ChatMessage],
    max_tokens: u32,
    stream: bool,
}

#[derive(Deserialize)]
struct CompletionResponse {
    #[serde(default)]
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: Option<ResponseMessage>,
}

#[derive(Deserialize)]
struct ResponseMessage {
    #[serde(default)]
    content: Option<String>,
}

/// 从成功响应中取出第一条文本内容。
pub fn extract_content(body: &str) -> Result<String, AgentError> {
    let response: CompletionResponse = serde_json::from_str(body)?;
    response
        .choices
        .into_iter()
        .find_map(|choice| choice.message.and_then(|message| message.content))
        .ok_or(AgentError::EmptyResponse)
}

#[cfg(test)]
mod tests {
    use super::extract_content;

    #[test]
    fn extracts_first_text_content() {
        let body = r#"{"choices":[{"message":{"role":"assistant","content":"你好"}}]}"#;
        assert_eq!(extract_content(body).expect("content"), "你好");
    }

    #[test]
    fn rejects_response_without_content() {
        let body = r#"{"choices":[]}"#;
        assert!(extract_content(body).is_err());
    }
}
