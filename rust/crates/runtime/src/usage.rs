use crate::session::Session;

const DEFAULT_INPUT_COST_PER_MILLION: f64 = 15.0;
const DEFAULT_OUTPUT_COST_PER_MILLION: f64 = 75.0;
const DEFAULT_CACHE_CREATION_COST_PER_MILLION: f64 = 18.75;
const DEFAULT_CACHE_READ_COST_PER_MILLION: f64 = 1.5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelPricing {
    pub input_cost_per_million: f64,
    pub output_cost_per_million: f64,
    pub cache_creation_cost_per_million: f64,
    pub cache_read_cost_per_million: f64,
}

impl ModelPricing {
    #[must_use]
    pub const fn default_sonnet_tier() -> Self {
        Self {
            input_cost_per_million: DEFAULT_INPUT_COST_PER_MILLION,
            output_cost_per_million: DEFAULT_OUTPUT_COST_PER_MILLION,
            cache_creation_cost_per_million: DEFAULT_CACHE_CREATION_COST_PER_MILLION,
            cache_read_cost_per_million: DEFAULT_CACHE_READ_COST_PER_MILLION,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TokenUsage {
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cache_creation_input_tokens: u32,
    pub cache_read_input_tokens: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UsageCostEstimate {
    pub input_cost_usd: f64,
    pub output_cost_usd: f64,
    pub cache_creation_cost_usd: f64,
    pub cache_read_cost_usd: f64,
}

impl UsageCostEstimate {
    #[must_use]
    pub fn total_cost_usd(self) -> f64 {
        self.input_cost_usd
            + self.output_cost_usd
            + self.cache_creation_cost_usd
            + self.cache_read_cost_usd
    }
}

const fn pricing(input: f64, output: f64, cache_write: f64, cache_read: f64) -> ModelPricing {
    ModelPricing {
        input_cost_per_million: input,
        output_cost_per_million: output,
        cache_creation_cost_per_million: cache_write,
        cache_read_cost_per_million: cache_read,
    }
}

/// Returns published per-1M-token USD pricing for known models (updated Dec 2026).
/// Unknown models return `None` so callers can mark costs as `pricing=estimated-default`.
#[must_use]
pub fn pricing_for_model(model: &str) -> Option<ModelPricing> {
    let normalized = model.to_ascii_lowercase();
    // Late-2026 Anthropic published rates (checked before generic family fallbacks).
    if normalized.contains("claude-opus-5-5") {
        return Some(pricing(4.0, 20.0, 5.0, 0.4));
    }
    if normalized.contains("claude-opus-4-7") {
        return Some(pricing(5.0, 25.0, 6.25, 0.5));
    }
    if normalized.contains("claude-sonnet-5-5") {
        return Some(pricing(2.0, 10.0, 2.5, 0.2));
    }
    if normalized.contains("claude-haiku-5-5") {
        return Some(pricing(0.1, 0.5, 0.125, 0.01));
    }
    // Late-2026 OpenAI GPT-5 / GPT-6 series.
    if normalized.contains("gpt-6") && normalized.contains("astra") {
        return Some(pricing(10.0, 50.0, 10.0, 1.0));
    }
    if normalized.contains("gpt-6.1-terra") || normalized.contains("gpt-6-1-terra") {
        return Some(pricing(1.0, 5.0, 1.0, 0.1));
    }
    if normalized.contains("gpt-6") && normalized.contains("sol") {
        return Some(pricing(2.0, 10.0, 2.0, 0.2));
    }
    if normalized.contains("gpt-5.4-pro") || normalized.contains("gpt-5.5-pro") {
        return Some(pricing(30.0, 180.0, 30.0, 3.0));
    }
    if normalized.contains("gpt-5.5") || normalized.contains("gpt-5.6-sol") {
        return Some(pricing(5.0, 30.0, 5.0, 0.5));
    }
    if normalized.contains("gpt-5.4") {
        return Some(pricing(2.5, 15.0, 2.5, 0.25));
    }
    if normalized.contains("gpt-5-nano") || normalized.contains("gpt-5.4-nano") {
        return Some(pricing(0.05, 0.4, 0.05, 0.005));
    }
    // DeepSeek V4 Flash standard rate.
    if normalized.contains("deepseek-flash") || normalized.contains("deepseek-v4.1-flash") {
        return Some(pricing(0.15, 0.6, 0.15, 0.015));
    }
    // Google Gemini 2.5 / 3.x / 4.x published Developer API rates (<= 200K tier).
    if normalized.contains("gemini-4-carbon") || normalized.contains("gemini-4-argon") {
        return Some(pricing(4.0, 20.0, 4.0, 0.4));
    }
    if normalized.contains("gemini-4-neon") {
        return Some(pricing(3.0, 15.0, 3.0, 0.3));
    }
    if normalized.contains("gemini-4-hydrogen") {
        return Some(pricing(1.5, 7.5, 1.5, 0.15));
    }
    if normalized.contains("gemini-3.8-flash") || normalized.contains("gemini-3.6-flash") {
        return Some(pricing(0.75, 3.75, 0.75, 0.075));
    }
    if normalized.contains("gemini-3.1-pro") {
        return Some(pricing(2.0, 12.0, 2.0, 0.2));
    }
    if normalized.contains("gemini-2.5-flash-lite") {
        return Some(pricing(0.1, 0.4, 0.1, 0.01));
    }
    if normalized.contains("gemini-2.5-pro") {
        return Some(pricing(1.25, 10.0, 1.25, 0.125));
    }
    // Existing legacy Claude family fallbacks preserved for backwards compatibility.
    if normalized.contains("haiku") {
        return Some(pricing(1.0, 5.0, 1.25, 0.1));
    }
    if normalized.contains("opus") {
        return Some(pricing(15.0, 75.0, 18.75, 1.5));
    }
    if normalized.contains("sonnet") {
        return Some(ModelPricing::default_sonnet_tier());
    }
    None
}

impl TokenUsage {
    #[must_use]
    pub fn total_tokens(self) -> u32 {
        self.input_tokens
            + self.output_tokens
            + self.cache_creation_input_tokens
            + self.cache_read_input_tokens
    }

    /// 单轮上下文窗口实际占用：包含 prompt cache 读写与回复 token，避免开启缓存时严重低估。
    #[must_use]
    pub fn context_tokens(self) -> u32 {
        self.input_tokens
            .saturating_add(self.cache_creation_input_tokens)
            .saturating_add(self.cache_read_input_tokens)
            .saturating_add(self.output_tokens)
    }

    #[must_use]
    pub const fn saturating_add(self, other: Self) -> Self {
        Self {
            input_tokens: self.input_tokens.saturating_add(other.input_tokens),
            output_tokens: self.output_tokens.saturating_add(other.output_tokens),
            cache_creation_input_tokens: self
                .cache_creation_input_tokens
                .saturating_add(other.cache_creation_input_tokens),
            cache_read_input_tokens: self
                .cache_read_input_tokens
                .saturating_add(other.cache_read_input_tokens),
        }
    }

    /// Prompt cache hit ratio in `0.0..=1.0`, comparing cache-read tokens against
    /// all input tokens (`input + cache_write + cache_read`).
    #[must_use]
    pub fn cache_hit_ratio(self) -> f64 {
        let total_input = f64::from(self.input_tokens)
            + f64::from(self.cache_creation_input_tokens)
            + f64::from(self.cache_read_input_tokens);
        if total_input == 0.0 {
            0.0
        } else {
            f64::from(self.cache_read_input_tokens) / total_input
        }
    }

    #[must_use]
    pub fn estimate_cost_usd(self) -> UsageCostEstimate {
        self.estimate_cost_usd_with_pricing(ModelPricing::default_sonnet_tier())
    }

    #[must_use]
    pub fn estimate_cost_usd_with_pricing(self, pricing: ModelPricing) -> UsageCostEstimate {
        UsageCostEstimate {
            input_cost_usd: cost_for_tokens(self.input_tokens, pricing.input_cost_per_million),
            output_cost_usd: cost_for_tokens(self.output_tokens, pricing.output_cost_per_million),
            cache_creation_cost_usd: cost_for_tokens(
                self.cache_creation_input_tokens,
                pricing.cache_creation_cost_per_million,
            ),
            cache_read_cost_usd: cost_for_tokens(
                self.cache_read_input_tokens,
                pricing.cache_read_cost_per_million,
            ),
        }
    }

    #[must_use]
    pub fn summary_lines(self, label: &str) -> Vec<String> {
        self.summary_lines_for_model(label, None)
    }

    #[must_use]
    pub fn summary_lines_for_model(self, label: &str, model: Option<&str>) -> Vec<String> {
        let pricing = model.and_then(pricing_for_model);
        let cost = pricing.map_or_else(
            || self.estimate_cost_usd(),
            |pricing| self.estimate_cost_usd_with_pricing(pricing),
        );
        let model_suffix =
            model.map_or_else(String::new, |model_name| format!(" model={model_name}"));
        let pricing_suffix = if pricing.is_some() {
            ""
        } else if model.is_some() {
            " pricing=estimated-default"
        } else {
            ""
        };
        vec![
            format!(
                "{label}: total_tokens={} input={} output={} cache_write={} cache_read={} estimated_cost={}{}{}",
                self.total_tokens(),
                self.input_tokens,
                self.output_tokens,
                self.cache_creation_input_tokens,
                self.cache_read_input_tokens,
                format_usd(cost.total_cost_usd()),
                model_suffix,
                pricing_suffix,
            ),
            format!(
                "  cost breakdown: input={} output={} cache_write={} cache_read={}",
                format_usd(cost.input_cost_usd),
                format_usd(cost.output_cost_usd),
                format_usd(cost.cache_creation_cost_usd),
                format_usd(cost.cache_read_cost_usd),
            ),
        ]
    }
}

fn cost_for_tokens(tokens: u32, usd_per_million_tokens: f64) -> f64 {
    f64::from(tokens) / 1_000_000.0 * usd_per_million_tokens
}

#[must_use]
pub fn format_usd(amount: f64) -> String {
    format!("${amount:.4}")
}

/// Non-message model usage (e.g., subagents, background compaction, retries),
/// inspired by Pi 1.8's `pi.appendUsage()` ledger design.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalUsageRecord {
    pub source: String,
    pub model: Option<String>,
    pub usage: TokenUsage,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageTracker {
    latest_turn: TokenUsage,
    cumulative: TokenUsage,
    external_cumulative: TokenUsage,
    external_records: Vec<ExternalUsageRecord>,
    turns: u32,
}

impl UsageTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn from_session(session: &Session) -> Self {
        let mut tracker = Self::new();
        // Compaction moves messages into the archive; their billed usage is
        // still part of this branch, including after a durable resume.
        for message in session.archived.iter().chain(&session.messages) {
            if let Some(usage) = message.usage {
                tracker.record(usage);
            }
        }
        tracker
    }

    pub fn record(&mut self, usage: TokenUsage) {
        self.latest_turn = usage;
        self.cumulative = self.cumulative.saturating_add(usage);
        self.turns = self.turns.saturating_add(1);
    }

    /// Records auxiliary model usage that is not attached to a conversation message.
    pub fn record_external(
        &mut self,
        source: impl Into<String>,
        model: Option<String>,
        usage: TokenUsage,
    ) {
        self.external_cumulative = self.external_cumulative.saturating_add(usage);
        self.external_records.push(ExternalUsageRecord {
            source: source.into(),
            model,
            usage,
        });
    }

    #[must_use]
    pub fn current_turn_usage(&self) -> TokenUsage {
        self.latest_turn
    }

    #[must_use]
    pub fn cumulative_usage(&self) -> TokenUsage {
        self.cumulative
    }

    #[must_use]
    pub fn external_usage(&self) -> TokenUsage {
        self.external_cumulative
    }

    #[must_use]
    pub fn external_records(&self) -> &[ExternalUsageRecord] {
        &self.external_records
    }

    #[must_use]
    pub fn total_usage(&self) -> TokenUsage {
        self.cumulative.saturating_add(self.external_cumulative)
    }

    #[must_use]
    pub fn turns(&self) -> u32 {
        self.turns
    }

    #[must_use]
    pub fn cache_hit_ratio(&self) -> f64 {
        self.total_usage().cache_hit_ratio()
    }

    /// Snapshot breakdown combining conversation turns and external usage records,
    /// inspired by Codex CLI `/status` and Claude Code `/cost`.
    #[must_use]
    pub fn breakdown(&self, model: Option<&str>) -> UsageBreakdown {
        let total_usage = self.total_usage();
        let pricing = model.and_then(pricing_for_model);
        let cost = pricing.map_or_else(
            || total_usage.estimate_cost_usd(),
            |tier| total_usage.estimate_cost_usd_with_pricing(tier),
        );
        UsageBreakdown {
            turns: self.turns,
            message_usage: self.cumulative,
            external_usage: self.external_cumulative,
            external_record_count: self.external_records.len(),
            total_usage,
            cache_hit_ratio: total_usage.cache_hit_ratio(),
            estimated_cost_usd: cost.total_cost_usd(),
            uses_fallback_pricing: model.is_some() && pricing.is_none(),
        }
    }

    #[must_use]
    pub fn formatted_status_lines(&self, model: Option<&str>) -> Vec<String> {
        let breakdown = self.breakdown(model);
        let cache_percent = breakdown.cache_hit_ratio * 100.0;
        let pricing_note = if breakdown.uses_fallback_pricing {
            " (pricing=estimated-default)"
        } else {
            ""
        };
        let mut lines = vec![
            format!(
                "Turns: {} | Total tokens: {} | Cache hit: {cache_percent:.1}% | Est. cost: {}{pricing_note}",
                breakdown.turns,
                breakdown.total_usage.total_tokens(),
                format_usd(breakdown.estimated_cost_usd),
            ),
            format!(
                "  Input: {} | Cache write: {} | Cache read: {} | Output: {}",
                breakdown.total_usage.input_tokens,
                breakdown.total_usage.cache_creation_input_tokens,
                breakdown.total_usage.cache_read_input_tokens,
                breakdown.total_usage.output_tokens,
            ),
        ];
        if breakdown.external_record_count > 0 {
            lines.push(format!(
                "  External ledger: {} record(s), {} tokens",
                breakdown.external_record_count,
                breakdown.external_usage.total_tokens(),
            ));
        }
        lines
    }
}

/// Consolidated usage breakdown across main conversation turns and auxiliary records.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UsageBreakdown {
    pub turns: u32,
    pub message_usage: TokenUsage,
    pub external_usage: TokenUsage,
    pub external_record_count: usize,
    pub total_usage: TokenUsage,
    pub cache_hit_ratio: f64,
    pub estimated_cost_usd: f64,
    pub uses_fallback_pricing: bool,
}

/// Streaming latency and throughput metrics, measuring decode speed strictly from
/// the first streamed chunk (excluding TTFT), inspired by `OpenCode` 2.6.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamMetrics {
    pub ttft_ms: Option<u64>,
    pub total_ms: u64,
    pub output_tokens: u32,
    pub chunks: u32,
}

impl StreamMetrics {
    #[must_use]
    pub fn from_durations(
        ttft: Option<std::time::Duration>,
        total: std::time::Duration,
        output_tokens: u32,
        chunks: u32,
    ) -> Self {
        Self {
            ttft_ms: ttft.map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
            total_ms: u64::try_from(total.as_millis()).unwrap_or(u64::MAX),
            output_tokens,
            chunks,
        }
    }

    /// Decode throughput (`tokens / second`) measured strictly after the first token.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn tokens_per_second(&self) -> f64 {
        let decode_ms = self.total_ms.saturating_sub(self.ttft_ms.unwrap_or(0));
        if decode_ms == 0 || self.output_tokens == 0 {
            return 0.0;
        }
        f64::from(self.output_tokens) / (decode_ms as f64 / 1000.0)
    }

    #[must_use]
    pub fn formatted_summary(&self) -> String {
        let ttft = self
            .ttft_ms
            .map_or_else(|| "n/a".to_string(), |ms| format!("{ms}ms"));
        format!(
            "TTFT {ttft} | {:.1} tok/s | {} tok | {}ms",
            self.tokens_per_second(),
            self.output_tokens,
            self.total_ms,
        )
    }
}

/// Stateful recorder for a single streamed model response.
#[derive(Debug, Clone)]
pub struct StreamMetricsRecorder {
    started: std::time::Instant,
    first_chunk: Option<std::time::Instant>,
    chunks: u32,
}

impl Default for StreamMetricsRecorder {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamMetricsRecorder {
    #[must_use]
    pub fn new() -> Self {
        Self {
            started: std::time::Instant::now(),
            first_chunk: None,
            chunks: 0,
        }
    }

    pub fn record_chunk(&mut self) {
        if self.first_chunk.is_none() {
            self.first_chunk = Some(std::time::Instant::now());
        }
        self.chunks = self.chunks.saturating_add(1);
    }

    #[must_use]
    pub fn finish(self, output_tokens: u32) -> StreamMetrics {
        let now = std::time::Instant::now();
        let ttft = self
            .first_chunk
            .map(|instant| instant.saturating_duration_since(self.started));
        let total = now.saturating_duration_since(self.started);
        StreamMetrics::from_durations(ttft, total, output_tokens, self.chunks)
    }
}

#[cfg(test)]
#[allow(clippy::default_trait_access)]
mod tests {
    use super::{format_usd, pricing_for_model, TokenUsage, UsageTracker};
    use crate::session::{ContentBlock, ConversationMessage, MessageRole, Session};

    #[test]
    fn tracks_true_cumulative_usage() {
        let mut tracker = UsageTracker::new();
        tracker.record(TokenUsage {
            input_tokens: 10,
            output_tokens: 4,
            cache_creation_input_tokens: 2,
            cache_read_input_tokens: 1,
        });
        tracker.record(TokenUsage {
            input_tokens: 20,
            output_tokens: 6,
            cache_creation_input_tokens: 3,
            cache_read_input_tokens: 2,
        });

        assert_eq!(tracker.turns(), 2);
        assert_eq!(tracker.current_turn_usage().input_tokens, 20);
        assert_eq!(tracker.current_turn_usage().output_tokens, 6);
        assert_eq!(tracker.cumulative_usage().output_tokens, 10);
        assert_eq!(tracker.cumulative_usage().input_tokens, 30);
        assert_eq!(tracker.cumulative_usage().total_tokens(), 48);
    }

    #[test]
    fn computes_cost_summary_lines() {
        let usage = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 500_000,
            cache_creation_input_tokens: 100_000,
            cache_read_input_tokens: 200_000,
        };

        let cost = usage.estimate_cost_usd();
        assert_eq!(format_usd(cost.input_cost_usd), "$15.0000");
        assert_eq!(format_usd(cost.output_cost_usd), "$37.5000");
        let lines = usage.summary_lines_for_model("usage", Some("claude-sonnet-4-20250514"));
        assert!(lines[0].contains("estimated_cost=$54.6750"));
        assert!(lines[0].contains("model=claude-sonnet-4-20250514"));
        assert!(lines[1].contains("cache_read=$0.3000"));
    }

    #[test]
    fn supports_model_specific_pricing() {
        let usage = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 500_000,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
        };

        let haiku = pricing_for_model("claude-haiku-4-5-20251001").expect("haiku pricing");
        let opus = pricing_for_model("claude-opus-4-6").expect("opus pricing");
        let haiku_cost = usage.estimate_cost_usd_with_pricing(haiku);
        let opus_cost = usage.estimate_cost_usd_with_pricing(opus);
        assert_eq!(format_usd(haiku_cost.total_cost_usd()), "$3.5000");
        assert_eq!(format_usd(opus_cost.total_cost_usd()), "$52.5000");
    }

    #[test]
    fn marks_unknown_model_pricing_as_fallback() {
        let usage = TokenUsage {
            input_tokens: 100,
            output_tokens: 100,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
        };
        let lines = usage.summary_lines_for_model("usage", Some("custom-model"));
        assert!(lines[0].contains("pricing=estimated-default"));
    }

    #[test]
    fn reconstructs_usage_from_session_messages() {
        let session = Session {
            version: 1,
            meta: Default::default(),
            messages: vec![ConversationMessage {
                role: MessageRole::Assistant,
                blocks: vec![ContentBlock::Text {
                    text: "done".to_string(),
                }],
                usage: Some(TokenUsage {
                    input_tokens: 5,
                    output_tokens: 2,
                    cache_creation_input_tokens: 1,
                    cache_read_input_tokens: 0,
                }),
            }],
            archived: Vec::new(),
        };

        let tracker = UsageTracker::from_session(&session);
        assert_eq!(tracker.turns(), 1);
        assert_eq!(tracker.cumulative_usage().total_tokens(), 8);
    }

    #[test]
    fn tracks_external_usage_separately_and_in_total() {
        let mut tracker = UsageTracker::new();
        tracker.record(TokenUsage {
            input_tokens: 100,
            output_tokens: 20,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 50,
        });
        tracker.record_external(
            "subagent:explore",
            Some("claude-haiku-4-5".into()),
            TokenUsage {
                input_tokens: 40,
                output_tokens: 10,
                cache_creation_input_tokens: 5,
                cache_read_input_tokens: 0,
            },
        );
        assert_eq!(tracker.turns(), 1);
        assert_eq!(tracker.cumulative_usage().total_tokens(), 170);
        assert_eq!(tracker.external_usage().total_tokens(), 55);
        assert_eq!(tracker.total_usage().total_tokens(), 225);
        assert_eq!(tracker.external_records().len(), 1);
        assert_eq!(tracker.external_records()[0].source, "subagent:explore");
    }

    #[test]
    fn computes_cache_hit_ratio_and_status_breakdown() {
        assert!((TokenUsage::default().cache_hit_ratio() - 0.0).abs() < f64::EPSILON);

        let mut tracker = UsageTracker::new();
        tracker.record(TokenUsage {
            input_tokens: 100,
            output_tokens: 50,
            cache_creation_input_tokens: 100,
            cache_read_input_tokens: 600,
        });
        tracker.record_external(
            "compact",
            Some("claude-haiku-4-5".into()),
            TokenUsage {
                input_tokens: 200,
                output_tokens: 40,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 0,
            },
        );
        // cache_read = 600, total_input = 100 + 100 + 600 + 200 = 1000 -> 60.0%
        assert!((tracker.cache_hit_ratio() - 0.6).abs() < 1e-9);
        let breakdown = tracker.breakdown(Some("claude-haiku-4-5"));
        assert_eq!(breakdown.turns, 1);
        assert_eq!(breakdown.external_record_count, 1);
        assert!(!breakdown.uses_fallback_pricing);
        let lines = tracker.formatted_status_lines(Some("unknown-model"));
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("Cache hit: 60.0%"));
        assert!(lines[0].contains("pricing=estimated-default"));
        assert!(lines[2].contains("External ledger: 1 record(s), 240 tokens"));
    }

    #[test]
    fn supports_late_2026_flagship_pricing() {
        let usage = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
        };
        for (model, expected) in [
            ("claude-opus-4-7", "$30.0000"),
            ("claude-opus-5-5", "$24.0000"),
            ("claude-sonnet-5-5", "$12.0000"),
            ("claude-haiku-5-5", "$0.6000"),
            ("gpt-6.3-astra", "$60.0000"),
            ("gpt-6.1-terra", "$6.0000"),
            ("gpt-6.2-sol", "$12.0000"),
            ("gpt-5.4", "$17.5000"),
            ("deepseek-v4.1-flash", "$0.7500"),
            ("gemini-4-carbon", "$24.0000"),
            ("gemini-4-neon", "$18.0000"),
            ("gemini-4-hydrogen", "$9.0000"),
            ("gemini-3.8-flash", "$4.5000"),
            ("gemini-2.5-pro", "$11.2500"),
        ] {
            let tier = pricing_for_model(model).expect("known model pricing");
            let total = usage.estimate_cost_usd_with_pricing(tier).total_cost_usd();
            assert_eq!(format_usd(total), expected, "model={model}");
        }
        assert!(pricing_for_model("totally-unknown-model").is_none());
    }

    #[test]
    fn computes_stream_ttft_and_decode_throughput() {
        use std::time::Duration;
        let metrics = super::StreamMetrics::from_durations(
            Some(Duration::from_millis(400)),
            Duration::from_millis(2400),
            100,
            12,
        );
        assert_eq!(metrics.ttft_ms, Some(400));
        assert_eq!(metrics.total_ms, 2400);
        // Decode time is 2400 - 400 = 2000ms -> 50.0 tok/s.
        assert!((metrics.tokens_per_second() - 50.0).abs() < 1e-9);
        assert_eq!(
            metrics.formatted_summary(),
            "TTFT 400ms | 50.0 tok/s | 100 tok | 2400ms"
        );

        let zero = super::StreamMetrics::from_durations(None, Duration::from_millis(0), 0, 0);
        assert!((zero.tokens_per_second() - 0.0).abs() < f64::EPSILON);
        assert!(zero.formatted_summary().starts_with("TTFT n/a"));

        let mut recorder = super::StreamMetricsRecorder::new();
        recorder.record_chunk();
        recorder.record_chunk();
        let captured = recorder.finish(10);
        assert_eq!(captured.chunks, 2);
        assert!(captured.ttft_ms.is_some());
        assert_eq!(captured.output_tokens, 10);
    }
}
