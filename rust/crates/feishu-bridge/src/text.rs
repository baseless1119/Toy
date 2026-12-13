//! 纯文本处理：剥离 @ 前缀、按字符切分长答案。

/// 去掉文本开头的 @ 提及。
///
/// 飞书文本消息里的提及是 `@_user_1` 这样的占位符，具体 key 由事件里的
/// `mentions` 给出。这里只处理开头连续的提及，正文中后出现的 @ 保持原样。
#[must_use]
pub fn strip_mention_prefix(text: &str, mention_keys: &[String]) -> String {
    let mut rest = text.trim_start();
    loop {
        let before = rest;
        for key in mention_keys {
            if key.is_empty() {
                continue;
            }
            if let Some(after) = rest.strip_prefix(key.as_str()) {
                rest = after.trim_start();
                break;
            }
        }
        if rest == before {
            break;
        }
    }
    rest.trim().to_string()
}

/// 按字符切分文本，保证每段不超过 `limit` 个字符且不破坏 UTF-8。
#[must_use]
pub fn split_message(text: &str, limit: usize) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    if limit == 0 || text.len() <= limit {
        return vec![text.to_string()];
    }
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut count = 0usize;
    for (byte_index, _) in text.char_indices() {
        if count == limit {
            chunks.push(text[start..byte_index].to_string());
            start = byte_index;
            count = 0;
        }
        count += 1;
    }
    if start < text.len() {
        chunks.push(text[start..].to_string());
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::{split_message, strip_mention_prefix};

    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    #[test]
    fn strips_single_and_multiple_mentions() {
        assert_eq!(
            strip_mention_prefix("@_user_1 帮我看看", &keys(&["@_user_1"])),
            "帮我看看"
        );
        assert_eq!(
            strip_mention_prefix("@_user_1 @_user_2\n你好", &keys(&["@_user_1", "@_user_2"])),
            "你好"
        );
    }

    #[test]
    fn keeps_text_when_mention_is_not_at_start() {
        assert_eq!(
            strip_mention_prefix("请 @_user_1 看一下", &keys(&["@_user_1"])),
            "请 @_user_1 看一下"
        );
        assert_eq!(strip_mention_prefix("  普通消息  ", &keys(&[])), "普通消息");
    }

    #[test]
    fn splits_on_char_boundaries() {
        let text = "你好世界".repeat(3);
        let chunks = split_message(&text, 5);
        assert_eq!(chunks.len(), 3);
        assert!(chunks.iter().all(|chunk| chunk.chars().count() <= 5));
        assert_eq!(chunks.concat(), text);
    }

    #[test]
    fn handles_short_and_empty_text() {
        assert_eq!(split_message("短", 4000), vec!["短".to_string()]);
        assert_eq!(split_message("", 4000), [] as [std::string::String; 0]);
    }
}
