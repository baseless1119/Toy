//! Optional, read-only model metadata. Missing fields are not a capacity of zero.
use std::time::Duration;

use serde_json::Value;

use super::{AnthropicClient, ApiProtocol, ANTHROPIC_VERSION};

const MAX_METADATA_BYTES: usize = 1_048_576;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModelLimits {
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
}

impl AnthropicClient {
    /// Query explicit context limits for the exact configured model.
    ///
    /// No generation, retries, redirects or requests to unrelated hosts. The
    /// entire lookup (including both routes) is bounded to five seconds.
    pub async fn model_context_window(&self, model: &str) -> Option<u32> {
        self.model_limits(model).await.context_window
    }

    /// Context and output are separate limits; an output cap is never used as
    /// the model's context window. Unsupported metadata stays unknown.
    pub async fn model_limits(&self, model: &str) -> ModelLimits {
        tokio::time::timeout(Duration::from_secs(5), self.lookup_model_limits(model))
            .await
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    async fn lookup_model_limits(&self, model: &str) -> Option<ModelLimits> {
        if model.trim().is_empty() {
            return None;
        }
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .danger_accept_invalid_certs(self.accept_invalid_certs);
        if self.no_proxy {
            builder = builder.no_proxy();
        }
        for certificate in &self.ca_certificates {
            builder = builder.add_root_certificate(certificate.clone());
        }
        let http = builder.build().ok()?;
        let mut list_url = reqwest::Url::parse(self.base_url.trim()).ok()?;
        if !matches!(list_url.scheme(), "http" | "https")
            || !list_url.username().is_empty()
            || list_url.password().is_some()
        {
            return None;
        }
        list_url.set_query(None);
        list_url.set_fragment(None);
        let base_path = list_url.path().trim_end_matches('/');
        let path = match self.protocol {
            ApiProtocol::Anthropic if !base_path.ends_with("/v1") => {
                format!("{base_path}/v1/models")
            }
            ApiProtocol::CodexAppServer => format!("{base_path}/v1/models"),
            ApiProtocol::Anthropic | ApiProtocol::OpenAi => format!("{base_path}/models"),
        };
        list_url.set_path(&path);
        let mut detail_url = list_url.clone();
        detail_url.path_segments_mut().ok()?.push(model.trim());
        // Detail routes avoid pagination. Many compatibility servers only
        // implement the list route, so fall back to that exact same endpoint.
        let mut result = ModelLimits::default();
        for url in [detail_url, list_url] {
            let request = http.get(url).header("accept", "application/json");
            let request = match self.protocol {
                ApiProtocol::Anthropic => self
                    .auth
                    .apply(request.header("anthropic-version", ANTHROPIC_VERSION)),
                ApiProtocol::OpenAi | ApiProtocol::CodexAppServer => {
                    self.auth.apply_openai(request)
                }
            };
            let request = match &self.user_agent {
                Some(agent) => request.header("user-agent", agent),
                None => request,
            };
            let Ok(mut response) = request.send().await else {
                continue;
            };
            if !response.status().is_success()
                || response
                    .content_length()
                    .is_some_and(|size| size > MAX_METADATA_BYTES as u64)
            {
                continue;
            }
            let mut body = Vec::new();
            while let Ok(Some(chunk)) = response.chunk().await {
                if body.len().saturating_add(chunk.len()) > MAX_METADATA_BYTES {
                    return None;
                }
                body.extend_from_slice(&chunk);
            }
            if let Ok(value) = serde_json::from_slice(&body) {
                if let Some(limits) = limits_from_metadata(&value, model.trim()) {
                    result.context_window = result.context_window.or(limits.context_window);
                    result.max_output_tokens =
                        result.max_output_tokens.or(limits.max_output_tokens);
                    if result.context_window.is_some() && result.max_output_tokens.is_some() {
                        break;
                    }
                }
            }
        }
        Some(result)
    }
}

fn valid_window(value: &Value) -> Option<u32> {
    let tokens = value.as_u64()?;
    (1_000..=100_000_000)
        .contains(&tokens)
        .then(|| u32::try_from(tokens).ok())
        .flatten()
}

fn model_limit(value: &Value) -> Option<u32> {
    // Never infer a context limit from max_tokens / max_output_tokens.
    let limits = [
        "context_window",
        "context_length",
        "max_context_tokens",
        "max_context_length",
        "modelContextWindow",
        "max_input_tokens",
        "max_model_len",
        "max_input_length",
        "contextWindow",
        "contextLength",
    ];
    // A router can advertise a larger model limit than the serving provider's
    // limit. Use the smaller explicit limit when both are present.
    let nested = [
        value.pointer("/top_provider/context_length"),
        value.pointer("/model_info/max_input_tokens"),
        value.pointer("/config/max_position_embeddings"),
        value.pointer("/limits/context"),
        value.pointer("/limit/context"),
    ];
    limits
        .iter()
        .filter_map(|field| value.get(field).and_then(valid_window))
        .chain(nested.into_iter().flatten().filter_map(valid_window))
        .min()
}

/// Accept only exact model identities, even on a model-specific route. Proxies
/// sometimes return a default model or an unfiltered catalog for every URL.
fn limits_from_metadata(value: &Value, model: &str) -> Option<ModelLimits> {
    let matches = |entry: &&Value| {
        entry
            .get("id")
            .or_else(|| entry.get("model"))
            .and_then(Value::as_str)
            == Some(model)
    };
    let entries = value
        .get("data")
        .or_else(|| value.get("models"))
        .unwrap_or(value);
    if let Some(list) = entries.as_array() {
        list.iter().find(matches).map(entry_limits)
    } else if matches(&entries) {
        Some(entry_limits(entries))
    } else {
        None
    }
}

fn entry_limits(value: &Value) -> ModelLimits {
    let output = [
        value.get("max_output_tokens"),
        value.get("max_completion_tokens"),
        value.pointer("/top_provider/max_completion_tokens"),
        value.pointer("/limits/output"),
        value.pointer("/limit/output"),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_u64)
    .filter(|tokens| (1..=100_000_000).contains(tokens))
    .filter_map(|tokens| u32::try_from(tokens).ok())
    .min();
    ModelLimits {
        context_window: model_limit(value),
        max_output_tokens: output,
    }
}

#[cfg(test)]
#[path = "models_tests.rs"]
mod tests;
