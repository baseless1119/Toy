use std::fmt::{Display, Formatter};

#[derive(Debug)]
pub enum AgentError {
    MissingApiKey,
    Http(String),
    Io(std::io::Error),
    Json(serde_json::Error),
    Api { status: u16, message: String },
    EmptyResponse,
}

impl Display for AgentError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingApiKey => write!(
                f,
                "未配置 API key，请设置 AGENT_API_KEY（或 DEEPSEEK_API_KEY / OPENAI_API_KEY）"
            ),
            Self::Http(error) => write!(f, "http error: {error}"),
            Self::Io(error) => write!(f, "io error: {error}"),
            Self::Json(error) => write!(f, "json error: {error}"),
            Self::Api { status, message } => {
                write!(f, "目标模型返回 {status}: {message}")
            }
            Self::EmptyResponse => write!(f, "目标模型返回成功但 choices 中没有文本内容"),
        }
    }
}

impl std::error::Error for AgentError {}

impl From<reqwest::Error> for AgentError {
    fn from(value: reqwest::Error) -> Self {
        Self::Http(value.to_string())
    }
}

impl From<std::io::Error> for AgentError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for AgentError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}
