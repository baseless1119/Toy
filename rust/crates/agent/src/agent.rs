use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::client::{self, ChatClient};
use crate::error::AgentError;
use crate::logging::{now_unix_ms, RequestLogEntry, RequestLogger};
use crate::message::ChatMessage;
use crate::message_builder::{build_messages, BuildReport};

pub const DEFAULT_BASE_URL: &str = "https://api.deepseek.com";
pub const DEFAULT_MAX_TOKENS: u32 = 1024;
const ERROR_BODY_PREVIEW_LIMIT: usize = 800;

/// 400 报错中与续写引导相关的关键词。
const GUIDANCE_400_HINTS: &[&str] = &[
    "assistant",
    "role",
    "last message",
    "final message",
    "must end",
    "ends with",
    "end with",
    "conversation",
    "助手",
    "角色",
    "末尾",
    "最后一条",
];

#[derive(Debug, Clone)]
pub struct AgentOptions {
    pub base_url: String,
    pub api_key: String,
    pub log_dir: PathBuf,
    pub max_tokens: u32,
}

impl AgentOptions {
    pub fn from_env() -> Result<Self, AgentError> {
        let api_key = api_key_from_env().ok_or(AgentError::MissingApiKey)?;
        let max_tokens = std::env::var("AGENT_MAX_TOKENS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(DEFAULT_MAX_TOKENS);

        Ok(Self {
            base_url: std::env::var("AGENT_BASE_URL")
                .unwrap_or_else(|_| DEFAULT_BASE_URL.to_string()),
            api_key,
            log_dir: RequestLogger::default_dir(),
            max_tokens,
        })
    }
}

/// 按优先级读取密钥环境变量：`AGENT_API_KEY` → `DEEPSEEK_API_KEY` → `OPENAI_API_KEY`。
#[must_use]
pub fn api_key_from_env() -> Option<String> {
    ["AGENT_API_KEY", "DEEPSEEK_API_KEY", "OPENAI_API_KEY"]
        .iter()
        .find_map(|key| {
            std::env::var(key)
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub content: String,
    pub fallback_used: bool,
}

/// 极简循环：原始 messages → 构造 → 发请求。回退标志只在本进程有效。
#[derive(Debug)]
pub struct Agent {
    client: ChatClient,
    logger: RequestLogger,
    max_tokens: u32,
    guidance_enabled: AtomicBool,
}

impl Agent {
    pub fn new(options: AgentOptions) -> Result<Self, AgentError> {
        if options.api_key.trim().is_empty() {
            return Err(AgentError::MissingApiKey);
        }
        Ok(Self {
            client: ChatClient::new(options.base_url, options.api_key),
            logger: RequestLogger::new(options.log_dir),
            max_tokens: options.max_tokens,
            guidance_enabled: AtomicBool::new(true),
        })
    }

    #[must_use]
    pub fn guidance_enabled(&self) -> bool {
        self.guidance_enabled.load(Ordering::SeqCst)
    }

    #[must_use]
    pub fn log_dir(&self) -> &std::path::Path {
        self.logger.dir()
    }

    pub fn complete(
        &self,
        messages: &[ChatMessage],
        model: &str,
    ) -> Result<Completion, AgentError> {
        let mut fallback_used = false;
        let mut attempt = 1_u32;

        loop {
            let guidance_enabled = self.guidance_enabled();
            let (constructed, report) = build_messages(messages, model, guidance_enabled);
            self.write_log(
                model,
                attempt,
                fallback_used,
                guidance_enabled,
                &report,
                messages,
                &constructed,
            );

            let response = self.client.send(model, &constructed, self.max_tokens)?;
            if (200..300).contains(&response.status) {
                let content = client::extract_content(&response.body)?;
                return Ok(Completion {
                    content,
                    fallback_used,
                });
            }

            if !fallback_used
                && guidance_enabled
                && is_guidance_related_400(response.status, &response.body)
            {
                self.guidance_enabled.store(false, Ordering::SeqCst);
                eprintln!("[guidance disabled for model={model}]");
                fallback_used = true;
                attempt += 1;
                continue;
            }

            return Err(AgentError::Api {
                status: response.status,
                message: preview(&response.body),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn write_log(
        &self,
        model: &str,
        attempt: u32,
        fallback: bool,
        guidance_enabled: bool,
        report: &BuildReport,
        original: &[ChatMessage],
        constructed: &[ChatMessage],
    ) {
        let entry = RequestLogEntry {
            ts_unix_ms: now_unix_ms(),
            model,
            attempt,
            fallback,
            guidance_enabled,
            guidance_appended: report.guidance_appended,
            history_normalized: report.history_normalized,
            system_header_inserted: report.system_header_inserted,
            original_messages: original,
            constructed_messages: constructed,
        };
        if let Err(error) = self.logger.log(&entry) {
            eprintln!("[agent log warning] 写入日志失败: {error}");
        }
    }
}

/// 判断 400 是否与 assistant 角色 / 末尾消息格式有关。
#[must_use]
pub fn is_guidance_related_400(status: u16, body: &str) -> bool {
    if status != 400 {
        return false;
    }
    let body = body.to_ascii_lowercase();
    GUIDANCE_400_HINTS.iter().any(|hint| body.contains(hint))
}

fn preview(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.chars().count() <= ERROR_BODY_PREVIEW_LIMIT {
        return trimmed.to_string();
    }
    let mut out = trimmed
        .chars()
        .take(ERROR_BODY_PREVIEW_LIMIT)
        .collect::<String>();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::is_guidance_related_400;

    #[test]
    fn detects_assistant_related_400() {
        assert!(is_guidance_related_400(
            400,
            r#"{"error":{"message":"last message role must be user, got assistant"}}"#
        ));
        assert!(is_guidance_related_400(400, "最后一条消息角色应为 user"));
    }

    #[test]
    fn ignores_other_statuses_and_errors() {
        assert!(!is_guidance_related_400(401, "assistant role"));
        assert!(!is_guidance_related_400(400, "max_tokens is too large"));
    }
}
