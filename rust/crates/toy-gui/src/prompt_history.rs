//! Bounded deduplicated prompt history for quick recall in the GUI composer,
//! inspired by `OpenCode` 2.6 (up to 200 entries with draft preservation).
use std::collections::VecDeque;

const MAX_PROMPT_HISTORY: usize = 200;

#[derive(Debug, Clone, Default)]
pub(crate) struct PromptHistory {
    entries: VecDeque<String>,
    /// `None` when editing the live draft; `Some(idx)` indexes `entries` from oldest (`0`).
    cursor: Option<usize>,
    saved_draft: String,
}

impl PromptHistory {
    pub(crate) fn push(&mut self, raw: &str) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        self.entries.retain(|entry| entry != trimmed);
        if self.entries.len() >= MAX_PROMPT_HISTORY {
            self.entries.pop_front();
        }
        self.entries.push_back(trimmed.to_string());
        self.reset_cursor();
    }

    pub(crate) fn is_browsing(&self) -> bool {
        self.cursor.is_some()
    }

    pub(crate) fn reset_cursor(&mut self) {
        self.cursor = None;
        self.saved_draft.clear();
    }

    pub(crate) fn navigate_prev(&mut self, current_input: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let next_idx = match self.cursor {
            None => {
                self.saved_draft = current_input.to_string();
                self.entries.len() - 1
            }
            Some(0) => return None,
            Some(idx) => idx - 1,
        };
        self.cursor = Some(next_idx);
        self.entries.get(next_idx).cloned()
    }

    pub(crate) fn navigate_next(&mut self) -> Option<String> {
        let idx = self.cursor?;
        if idx + 1 < self.entries.len() {
            let next_idx = idx + 1;
            self.cursor = Some(next_idx);
            self.entries.get(next_idx).cloned()
        } else {
            self.cursor = None;
            Some(std::mem::take(&mut self.saved_draft))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PromptHistory, MAX_PROMPT_HISTORY};

    #[test]
    fn deduplicates_bounds_and_preserves_unsent_draft() {
        let mut history = PromptHistory::default();
        history.push("   \n  ");
        assert!(history.navigate_prev("draft").is_none());

        history.push("first");
        history.push("second");
        history.push("first");

        assert_eq!(
            history.navigate_prev("unsent draft").as_deref(),
            Some("first")
        );
        assert!(history.is_browsing());
        assert_eq!(history.navigate_prev("first").as_deref(), Some("second"));
        assert!(history.navigate_prev("second").is_none());
        assert_eq!(history.navigate_next().as_deref(), Some("first"));
        assert_eq!(history.navigate_next().as_deref(), Some("unsent draft"));
        assert!(!history.is_browsing());

        for i in 0..(MAX_PROMPT_HISTORY + 25) {
            history.push(&format!("prompt-{i}"));
        }
        assert_eq!(history.entries.len(), MAX_PROMPT_HISTORY);
        assert_eq!(
            history.entries.front().map(String::as_str),
            Some("prompt-25")
        );
        assert_eq!(
            history.entries.back().map(String::as_str),
            Some("prompt-224")
        );
    }
}
