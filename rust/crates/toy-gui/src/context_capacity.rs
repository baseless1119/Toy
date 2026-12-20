//! Automatic context discovery, kept out of the UI thread and persisted settings.
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use crate::settings::Settings;

const SUCCESS_TTL: Duration = Duration::from_hours(6);
const FAILURE_TTL: Duration = Duration::from_mins(5);
const CACHE_LIMIT: usize = 32;
const UNKNOWN_BUDGET: u32 = 32_768;
const REQUEST_OVERHEAD: u32 = 9_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Configured,
    Endpoint,
    Published,
    Remote,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Capacity {
    pub tokens: Option<u32>,
    pub source: Source,
}

impl Capacity {
    pub fn description(self) -> String {
        match (self.tokens, self.source) {
            (Some(tokens), Source::Configured) => format!("{tokens} tokens · 模型设置"),
            (Some(tokens), Source::Endpoint) => format!("{tokens} tokens · 接口返回"),
            (Some(tokens), Source::Published) => {
                format!("{tokens} tokens · 公开规格（代理可能有不同限制）")
            }
            (_, Source::Remote) => {
                "容量由远端 Codex 管理 · 接口未返回容量，不显示占用百分比".into()
            }
            _ => format!("容量未知 · 暂按 {UNKNOWN_BUDGET} tokens 规划请求，不显示占用百分比"),
        }
    }

    pub fn budget(self) -> u32 {
        self.tokens.unwrap_or(UNKNOWN_BUDGET)
    }
}

// Contains credentials so changing credentials invalidates account-specific
// metadata. Never derive Debug, log or persist this key.
#[derive(Clone, PartialEq, Eq)]
struct EndpointKey {
    base: String,
    model: String,
    protocol: api::ApiProtocol,
    token: String,
    auth: crate::settings::TokenKind,
    ua: String,
    insecure: bool,
    ca: String,
    env_ca: Option<std::ffi::OsString>,
    env_base: String,
    no_proxy: bool,
}

impl EndpointKey {
    fn new(settings: &Settings) -> Self {
        let base = settings.base_url.trim().trim_end_matches('/').to_owned();
        let env_base = if base.is_empty() {
            api::read_base_url()
        } else {
            String::new()
        };
        Self {
            base,
            model: settings.model.trim().to_owned(),
            protocol: settings.protocol,
            token: settings.token.trim().to_owned(),
            auth: settings.token_kind,
            ua: settings.user_agent.clone(),
            insecure: settings.accept_invalid_certs,
            ca: settings.ca_cert_path.clone(),
            env_ca: std::env::var_os("TOY_CA_CERT"),
            env_base,
            no_proxy: settings.no_proxy,
        }
    }
}

struct Entry {
    key: EndpointKey,
    limits: api::ModelLimits,
    checked: Instant,
}

#[derive(Default)]
pub(crate) struct Discovery {
    entries: VecDeque<Entry>,
    active: Option<(EndpointKey, Receiver<api::ModelLimits>)>,
    enabled: bool,
}

impl Discovery {
    pub fn start(&mut self) {
        self.enabled = true;
    }

    fn store(&mut self, key: EndpointKey, limits: api::ModelLimits) {
        self.entries.retain(|entry| entry.key != key);
        self.entries.push_back(Entry {
            key,
            limits,
            checked: Instant::now(),
        });
        while self.entries.len() > CACHE_LIMIT {
            self.entries.pop_front();
        }
    }

    pub fn is_querying(&self, settings: &Settings) -> bool {
        let key = EndpointKey::new(settings);
        self.active
            .as_ref()
            .is_some_and(|(active, _)| *active == key)
    }

    pub fn capacity(&self, settings: &Settings) -> Capacity {
        let parameters = settings.parameters();
        let configured = parameters.context;
        if parameters.reported_context > 0
            && (configured == 0 || parameters.reported_context <= configured)
        {
            return Capacity {
                tokens: Some(parameters.reported_context),
                source: Source::Endpoint,
            };
        }
        if configured > 0 && settings.protocol != api::ApiProtocol::CodexAppServer {
            return Capacity {
                tokens: Some(configured),
                source: Source::Configured,
            };
        }
        let key = EndpointKey::new(settings);
        if let Some(tokens) = self
            .entries
            .iter()
            .rev()
            .find(|entry| entry.key == key && entry.checked.elapsed() < SUCCESS_TTL)
            .and_then(|entry| entry.limits.context_window)
        {
            return Capacity {
                tokens: Some(tokens),
                source: Source::Endpoint,
            };
        }
        if settings.protocol == api::ApiProtocol::CodexAppServer {
            return Capacity {
                tokens: None,
                source: Source::Remote,
            };
        }
        let tokens = published_capacity(&settings.model);
        Capacity {
            tokens,
            source: if tokens.is_some() {
                Source::Published
            } else {
                Source::Unknown
            },
        }
    }

    /// Choose a useful reply budget without carrying another model's saved cap.
    /// Unknown services retain a conservative output limit; known endpoint caps
    /// always take precedence over published limits.
    pub fn output_tokens(&self, settings: &Settings) -> u32 {
        let key = EndpointKey::new(settings);
        let endpoint = self
            .entries
            .iter()
            .rev()
            .find(|entry| entry.key == key && entry.checked.elapsed() < SUCCESS_TTL)
            .and_then(|entry| entry.limits.max_output_tokens);
        let configured = settings.parameters().output;
        if configured > 0 && settings.protocol != api::ApiProtocol::CodexAppServer {
            return configured
                .min(endpoint.unwrap_or(u32::MAX))
                .min(self.capacity(settings).budget().saturating_sub(1).max(1));
        }
        let model_limit = endpoint
            .or_else(|| published_output(&settings.model))
            .unwrap_or(8192);
        model_limit
            .min(64_000)
            .min((self.capacity(settings).budget() / 4).max(1))
    }

    /// Compact near the input budget, leaving output, prompt, tools and an
    /// additional 15% margin. Ignore legacy fixed thresholds, including zero.
    pub fn compact_tokens(&self, settings: &Settings) -> u32 {
        self.capacity(settings)
            .budget()
            .saturating_sub(self.output_tokens(settings))
            .saturating_sub(REQUEST_OVERHEAD)
            .saturating_mul(85)
            / 100
    }

    /// Only one bounded lookup can run at a time. A result from a previous model
    /// is cached under that model and can never overwrite the current selection.
    pub fn tick(&mut self, settings: &Settings, ctx: &eframe::egui::Context) {
        if !self.enabled {
            return;
        }
        if let Some((_, receiver)) = &self.active {
            match receiver.try_recv() {
                Ok(tokens) => {
                    if let Some((key, _)) = self.active.take() {
                        self.store(key, tokens);
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    if let Some((key, _)) = self.active.take() {
                        self.store(key, api::ModelLimits::default());
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let key = EndpointKey::new(settings);
        let fresh = self.entries.iter().any(|entry| {
            entry.key == key
                && entry.checked.elapsed()
                    < if entry.limits == api::ModelLimits::default() {
                        FAILURE_TTL
                    } else {
                        SUCCESS_TTL
                    }
        });
        if self.active.is_none() && !fresh && !settings.model.trim().is_empty() {
            let (tx, rx) = mpsc::channel();
            let settings = settings.clone();
            let repaint = ctx.clone();
            self.active = Some((key, rx));
            std::thread::spawn(move || {
                let tokens = query(&settings);
                let _ = tx.send(tokens);
                repaint.request_repaint();
            });
        }
        if self.active.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else {
            ctx.request_repaint_after(FAILURE_TTL);
        }
    }
}

fn query(settings: &Settings) -> api::ModelLimits {
    let Ok(runtime) = crate::client::shared_tokio_runtime() else {
        return api::ModelLimits::default();
    };
    let Ok(client) = crate::client::metadata_client(settings) else {
        return api::ModelLimits::default();
    };
    runtime.block_on(client.model_limits(settings.model.trim()))
}

fn normalize_published_model(model: &str) -> String {
    let trimmed = model.trim().to_ascii_lowercase();
    for prefix in [
        "anthropic/",
        "openai/",
        "google/",
        "deepseek/",
        "zhipu/",
        "moonshot/",
        "qwen/",
    ] {
        if let Some(stripped) = trimmed.strip_prefix(prefix) {
            return stripped.to_string();
        }
    }
    trimmed
}

/// Exact IDs only (after stripping well-known provider namespace prefixes).
/// Do not guess arbitrary versions, router aliases or model names containing
/// these strings. The endpoint always takes precedence.
pub(crate) fn published_capacity(model: &str) -> Option<u32> {
    match normalize_published_model(model).as_str() {
        "glm-4.6"
        | "glm-4.7"
        | "claude-sonnet-4-6"
        | "claude-opus-4-6"
        | "claude-haiku-4-5"
        | "claude-sonnet-4-5"
        | "claude-sonnet-4-5-20250929"
        | "claude-sonnet-4-20250514"
        | "claude-opus-4-20250514"
        | "claude-opus-4-1-20250805"
        | "claude-3-7-sonnet-20250219"
        | "claude-3-5-sonnet-20241022"
        | "claude-3-5-haiku-20241022" => Some(200_000),
        "claude-opus-4-7" | "claude-opus-5-5" | "claude-sonnet-5-5" | "claude-haiku-5-5"
        | "glm-5.3-flash" | "gpt-6-astra" | "gpt-6.3-astra" | "gpt-6.2-sol" | "gpt-6.1-terra" => {
            Some(1_000_000)
        }
        "gpt-5.1" | "gpt-5.2" => Some(400_000),
        "gpt-5.4" | "gpt-5.4-pro" | "gpt-5.5" => Some(1_050_000),
        "gpt-4.1" | "gpt-4.1-2025-04-14" | "gpt-4.1-mini" | "gpt-4.1-nano" => Some(1_047_576),
        "gpt-4o" | "gpt-4o-2024-08-06" | "gpt-4o-mini" | "deepseek-chat" | "deepseek-reasoner"
        | "kimi-k2" | "qwen3-coder-plus" => Some(128_000),
        "gemini-2.5-pro"
        | "gemini-2.5-flash"
        | "gemini-3.8-flash"
        | "gemini-4-carbon"
        | "gemini-4-neon"
        | "gemini-4-hydrogen"
        | "deepseek-v4-flash"
        | "deepseek-v4-pro"
        | "deepseek-v4-flash-official"
        | "deepseek-v4-pro-official" => Some(1_048_576),
        _ => None,
    }
}

/// Baseline maximum outputs; optional extended-context tiers are excluded.
fn published_output(model: &str) -> Option<u32> {
    match normalize_published_model(model).as_str() {
        "claude-sonnet-4-6"
        | "claude-opus-4-6"
        | "claude-haiku-4-5"
        | "claude-sonnet-4-5"
        | "claude-sonnet-4-5-20250929"
        | "claude-sonnet-4-20250514"
        | "claude-3-7-sonnet-20250219" => Some(64_000),
        "claude-opus-4-20250514" | "claude-opus-4-1-20250805" => Some(32_000),
        "claude-3-5-sonnet-20241022" | "claude-3-5-haiku-20241022" | "deepseek-chat" => Some(8192),
        "gpt-4o" | "gpt-4o-2024-08-06" | "gpt-4o-mini" => Some(16_384),
        "gpt-4.1" | "gpt-4.1-2025-04-14" | "gpt-4.1-mini" | "gpt-4.1-nano" => Some(32_768),
        "claude-opus-4-7" | "claude-opus-5-5" | "claude-sonnet-5-5" | "gpt-5.1" | "gpt-5.2"
        | "gpt-5.4" | "gpt-5.4-pro" | "gpt-5.5" | "gpt-6-astra" | "gpt-6.3-astra"
        | "gpt-6.2-sol" | "gpt-6.1-terra" => Some(128_000),
        "gemini-2.5-pro" | "gemini-2.5-flash" | "gemini-3.8-flash" | "gemini-4-carbon"
        | "gemini-4-neon" | "gemini-4-hydrogen" | "deepseek-reasoner" => Some(65_536),
        _ => None,
    }
}

#[cfg(test)]
#[path = "context_capacity_tests.rs"]
mod tests;
