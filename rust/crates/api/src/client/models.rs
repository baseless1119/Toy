//! Optional, read-only model metadata. Missing fields are not a capacity of zero.
use std::time::Duration;

use serde_json::Value;

use crate::error::ApiError;

use super::{AnthropicClient, ApiProtocol, ANTHROPIC_VERSION};

const MAX_METADATA_BYTES: usize = 1_048_576;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModelLimits {
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
}

/// Outcome of probing `/models` endpoints for connectivity and capacity metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelProbe {
    /// At least one `/models` route returned HTTP 2xx.
    Limits(ModelLimits),
    /// Server responded over HTTP(S), but does not expose `/models` (e.g., 404/405/501).
    UnsupportedEndpoint(u16),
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
        match self.probe_model_limits(model).await {
            Ok(ModelProbe::Limits(limits)) => limits,
            Ok(ModelProbe::UnsupportedEndpoint(_)) | Err(_) => ModelLimits::default(),
        }
    }

    /// Probe `/models` reachability and return explicit errors for invalid URLs,
    /// transport/TLS failures, auth rejections, and 5xx server failures.
    pub async fn probe_model_limits(&self, model: &str) -> Result<ModelProbe, ApiError> {
        tokio::time::timeout(Duration::from_secs(5), self.lookup_model_probe(model))
            .await
            .map_err(|_| {
                ApiError::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "model metadata request timed out after 5s",
                ))
            })?
    }

    #[allow(clippy::too_many_lines)]
    async fn lookup_model_probe(&self, model: &str) -> Result<ModelProbe, ApiError> {
        let model = model.trim();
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
        let http = builder.build()?;
        let mut list_url = reqwest::Url::parse(self.base_url.trim()).map_err(|error| {
            ApiError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("invalid base url: {error}"),
            ))
        })?;
        if !matches!(list_url.scheme(), "http" | "https")
            || !list_url.username().is_empty()
            || list_url.password().is_some()
        {
            return Err(ApiError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "base url must be http or https without embedded credentials",
            )));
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
        let mut urls = Vec::with_capacity(2);
        if !model.is_empty() {
            let mut detail_url = list_url.clone();
            let pushed = if let Ok(mut segments) = detail_url.path_segments_mut() {
                segments.push(model);
                true
            } else {
                false
            };
            if pushed {
                urls.push(detail_url);
            }
        }
        urls.push(list_url);
        // Detail routes avoid pagination. Many compatibility servers only
        // implement the list route, so fall back to that exact same endpoint.
        let mut result = ModelLimits::default();
        let mut saw_success = false;
        let mut unsupported_status: Option<u16> = None;
        let mut last_api_error: Option<ApiError> = None;
        let mut last_transport_error: Option<ApiError> = None;
        for url in urls {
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
            let mut response = match request.send().await {
                Ok(response) => response,
                Err(error) => {
                    last_transport_error = Some(ApiError::from(error));
                    continue;
                }
            };
            let status = response.status();
            if !status.is_success() {
                if matches!(status.as_u16(), 404 | 405 | 501) {
                    unsupported_status = Some(status.as_u16());
                } else {
                    last_api_error = Some(ApiError::Api {
                        status,
                        error_type: None,
                        message: None,
                        body: format!("HTTP {}", status.as_u16()),
                        retryable: status.is_server_error() || status.as_u16() == 429,
                    });
                }
                continue;
            }
            saw_success = true;
            if response
                .content_length()
                .is_some_and(|size| size > MAX_METADATA_BYTES as u64)
            {
                continue;
            }
            let mut body = Vec::new();
            let mut oversized = false;
            while let Ok(Some(chunk)) = response.chunk().await {
                if body.len().saturating_add(chunk.len()) > MAX_METADATA_BYTES {
                    oversized = true;
                    break;
                }
                body.extend_from_slice(&chunk);
            }
            if oversized {
                continue;
            }
            if !model.is_empty() {
                if let Ok(value) = serde_json::from_slice(&body) {
                    if let Some(limits) = limits_from_metadata(&value, model) {
                        result.context_window = result.context_window.or(limits.context_window);
                        result.max_output_tokens =
                            result.max_output_tokens.or(limits.max_output_tokens);
                        if result.context_window.is_some() && result.max_output_tokens.is_some() {
                            break;
                        }
                    }
                }
            }
        }
        if saw_success {
            return Ok(ModelProbe::Limits(result));
        }
        if let Some(error) = last_api_error {
            return Err(error);
        }
        if let Some(status) = unsupported_status {
            return Ok(ModelProbe::UnsupportedEndpoint(status));
        }
        if let Some(error) = last_transport_error {
            return Err(error);
        }
        Ok(ModelProbe::Limits(result))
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
