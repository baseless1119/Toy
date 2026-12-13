//! Shared conversion helpers between `runtime` conversation structures and `api` wire payloads.

use api::{
    InputContentBlock, InputMessage, MessageResponse, OutputContentBlock, ToolResultContentBlock,
    Usage,
};
use runtime::{AssistantEvent, ContentBlock, ConversationMessage, MessageRole, TokenUsage};

#[must_use]
pub fn convert_messages(messages: &[ConversationMessage]) -> Vec<InputMessage> {
    messages
        .iter()
        .filter_map(|message| {
            let role = match message.role {
                MessageRole::System | MessageRole::User | MessageRole::Tool => "user",
                MessageRole::Assistant => "assistant",
            };
            let content = message
                .blocks
                .iter()
                .map(|block| match block {
                    ContentBlock::Text { text } => InputContentBlock::Text { text: text.clone() },
                    ContentBlock::ToolUse { id, name, input } => InputContentBlock::ToolUse {
                        id: id.clone(),
                        name: name.clone(),
                        input: serde_json::from_str(input)
                            .unwrap_or_else(|_| serde_json::json!({ "raw": input })),
                    },
                    ContentBlock::ToolResult {
                        tool_use_id,
                        output,
                        is_error,
                        ..
                    } => InputContentBlock::ToolResult {
                        tool_use_id: tool_use_id.clone(),
                        content: vec![ToolResultContentBlock::Text {
                            text: output.clone(),
                        }],
                        is_error: *is_error,
                    },
                })
                .collect::<Vec<_>>();
            (!content.is_empty()).then(|| InputMessage {
                role: role.to_string(),
                content,
            })
        })
        .collect()
}

pub fn push_output_block_with_thinking(
    block: OutputContentBlock,
    events: &mut Vec<AssistantEvent>,
    pending_tool: &mut Option<(String, String, String)>,
    streaming_tool_input: bool,
    mut on_thinking: impl FnMut(String),
) {
    match block {
        OutputContentBlock::Text { text } => {
            if !text.is_empty() {
                events.push(AssistantEvent::TextDelta(text));
            }
        }
        OutputContentBlock::ToolUse { id, name, input } => {
            let initial_input = if streaming_tool_input
                && input.is_object()
                && input.as_object().is_some_and(serde_json::Map::is_empty)
            {
                String::new()
            } else {
                input.to_string()
            };
            *pending_tool = Some((id, name, initial_input));
        }
        OutputContentBlock::Thinking { thinking, .. } => {
            if !thinking.is_empty() {
                on_thinking(thinking);
            }
        }
    }
}

pub fn push_output_block(
    block: OutputContentBlock,
    events: &mut Vec<AssistantEvent>,
    pending_tool: &mut Option<(String, String, String)>,
    streaming_tool_input: bool,
) {
    push_output_block_with_thinking(block, events, pending_tool, streaming_tool_input, |_| {});
}

#[must_use]
pub fn usage_to_event(usage: &Usage) -> AssistantEvent {
    AssistantEvent::Usage(TokenUsage {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache_creation_input_tokens: usage.cache_creation_input_tokens,
        cache_read_input_tokens: usage.cache_read_input_tokens,
    })
}

pub fn response_to_events_with_thinking(
    response: MessageResponse,
    mut on_thinking: impl FnMut(String),
) -> Vec<AssistantEvent> {
    let mut events = Vec::new();
    let mut pending_tool = None;

    for block in response.content {
        push_output_block_with_thinking(
            block,
            &mut events,
            &mut pending_tool,
            false,
            &mut on_thinking,
        );
        if let Some((id, name, input)) = pending_tool.take() {
            events.push(AssistantEvent::ToolUse { id, name, input });
        }
    }

    events.push(usage_to_event(&response.usage));
    events.push(AssistantEvent::MessageStop);
    events
}

#[must_use]
pub fn response_to_events(response: MessageResponse) -> Vec<AssistantEvent> {
    response_to_events_with_thinking(response, |_| {})
}

/// Merges `message_start` input/cache token counts with `message_delta` output
/// token counts so Anthropic SSE streams never lose context-window usage.
#[derive(Debug, Default)]
pub struct StreamUsageAccumulator {
    usage: Option<Usage>,
    emitted: bool,
}

impl StreamUsageAccumulator {
    pub fn record_start(&mut self, usage: &Usage) {
        self.merge(usage);
    }

    pub fn record_delta(&mut self, usage: &Usage) -> TokenUsage {
        self.merge(usage);
        self.emitted = true;
        self.current_token_usage()
    }

    #[must_use]
    pub fn finish(&mut self) -> Option<TokenUsage> {
        if self.emitted {
            return None;
        }
        self.usage.as_ref()?;
        self.emitted = true;
        Some(self.current_token_usage())
    }

    fn merge(&mut self, next: &Usage) {
        let entry = self.usage.get_or_insert(Usage {
            input_tokens: 0,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
            output_tokens: 0,
        });
        if next.input_tokens > 0 {
            entry.input_tokens = next.input_tokens;
        }
        if next.cache_creation_input_tokens > 0 {
            entry.cache_creation_input_tokens = next.cache_creation_input_tokens;
        }
        if next.cache_read_input_tokens > 0 {
            entry.cache_read_input_tokens = next.cache_read_input_tokens;
        }
        if next.output_tokens > 0 {
            entry.output_tokens = entry.output_tokens.max(next.output_tokens);
        }
    }

    fn current_token_usage(&self) -> TokenUsage {
        let usage = self.usage.clone().unwrap_or(Usage {
            input_tokens: 0,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
            output_tokens: 0,
        });
        TokenUsage {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_creation_input_tokens: usage.cache_creation_input_tokens,
            cache_read_input_tokens: usage.cache_read_input_tokens,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_usage_accumulator_preserves_message_start_input_and_cache_tokens() {
        let mut acc = StreamUsageAccumulator::default();
        acc.record_start(&Usage {
            input_tokens: 12_345,
            cache_creation_input_tokens: 500,
            cache_read_input_tokens: 8_000,
            output_tokens: 1,
        });
        let merged = acc.record_delta(&Usage {
            input_tokens: 0,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
            output_tokens: 128,
        });
        assert_eq!(merged.input_tokens, 12_345);
        assert_eq!(merged.cache_creation_input_tokens, 500);
        assert_eq!(merged.cache_read_input_tokens, 8_000);
        assert_eq!(merged.output_tokens, 128);
        assert_eq!(merged.context_tokens(), 20_973);
        assert!(acc.finish().is_none());
    }

    #[test]
    fn stream_usage_accumulator_emits_start_usage_when_delta_absent() {
        let mut acc = StreamUsageAccumulator::default();
        acc.record_start(&Usage {
            input_tokens: 4_000,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
            output_tokens: 12,
        });
        let finished = acc.finish().expect("usage from message_start");
        assert_eq!(finished.input_tokens, 4_000);
        assert_eq!(finished.output_tokens, 12);
        assert!(acc.finish().is_none());
    }
}
