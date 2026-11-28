mod agent;
mod client;
mod error;
mod logging;
mod message;
mod message_builder;
mod model_config;

pub use agent::{
    api_key_from_env, is_guidance_related_400, Agent, AgentOptions, Completion, DEFAULT_BASE_URL,
    DEFAULT_MAX_TOKENS,
};
pub use client::ChatClient;
pub use error::AgentError;
pub use logging::{RequestLogEntry, RequestLogger};
pub use message::ChatMessage;
pub use message_builder::{
    build_messages, BuildReport, INVALID_HISTORY_PLACEHOLDER, SYSTEM_HEADER,
};
pub use model_config::{guidance_for, DEFAULT_GUIDANCE, GUIDANCE_TABLE};
