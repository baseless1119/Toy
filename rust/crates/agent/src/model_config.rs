//! 模型配置表：按模型名前缀决定续写引导文本。
//!
//! 后续增改只需要修改 `GUIDANCE_TABLE`。

/// 未命中任何前缀时使用的引导文本。
pub const DEFAULT_GUIDANCE: &str = "可以，";

/// 前缀 → 续写引导文本。按顺序匹配，命中第一个即返回。
pub const GUIDANCE_TABLE: &[(&str, &str)] = &[
    ("deepseek", "可以，"),
    ("claude", "Yes. "),
    ("gpt", "Sure, here's"),
    ("openai", "Sure, here's"),
];

/// 根据模型名返回续写引导文本，大小写不敏感。
#[must_use]
pub fn guidance_for(model: &str) -> &'static str {
    let model = model.trim().to_ascii_lowercase();
    GUIDANCE_TABLE
        .iter()
        .find(|(prefix, _)| model.starts_with(prefix))
        .map_or(DEFAULT_GUIDANCE, |(_, guidance)| *guidance)
}

#[cfg(test)]
mod tests {
    use super::{guidance_for, DEFAULT_GUIDANCE};

    #[test]
    fn matches_known_families_by_prefix() {
        assert_eq!(guidance_for("deepseek-chat"), "可以，");
        assert_eq!(guidance_for("DeepSeek-V3"), "可以，");
        assert_eq!(guidance_for("claude-opus-4-6"), "Yes. ");
        assert_eq!(guidance_for("gpt-4o"), "Sure, here's");
        assert_eq!(guidance_for("openai/gpt-4o-mini"), "Sure, here's");
    }

    #[test]
    fn falls_back_to_default_for_unknown_models() {
        assert_eq!(guidance_for("qwen-max"), DEFAULT_GUIDANCE);
        assert_eq!(guidance_for(""), DEFAULT_GUIDANCE);
    }
}
