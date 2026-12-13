use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;

use crate::error::ApiError;
use crate::types::StreamEvent;

const COMPACT_THRESHOLD_BYTES: usize = 4096;
const MAX_SSE_FRAME_BYTES: usize = 32 * 1024 * 1024;
const MAX_RETAINED_BUFFER_CAPACITY: usize = 256 * 1024;

#[derive(Debug, Default)]
pub struct SseParser {
    buffer: Vec<u8>,
    cursor: usize,
    scan_pos: usize,
}

impl SseParser {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<StreamEvent>, ApiError> {
        let mut events = Vec::new();
        self.append_chunk(chunk)?;
        while let Some(range) = self.next_frame_range() {
            let frame = String::from_utf8_lossy(&self.buffer[range]);
            if let Some(event) = parse_frame(&frame)? {
                events.push(event);
            }
        }
        self.compact_buffer();
        Ok(events)
    }

    pub(crate) fn push_into(
        &mut self,
        chunk: &[u8],
        out: &mut VecDeque<StreamEvent>,
    ) -> Result<(), ApiError> {
        self.append_chunk(chunk)?;
        while let Some(range) = self.next_frame_range() {
            let frame = String::from_utf8_lossy(&self.buffer[range]);
            if let Some(event) = parse_frame(&frame)? {
                out.push_back(event);
            }
        }
        self.compact_buffer();
        Ok(())
    }

    pub fn finish(&mut self) -> Result<Vec<StreamEvent>, ApiError> {
        if self.cursor >= self.buffer.len() {
            self.reset_buffer();
            return Ok(Vec::new());
        }

        let result = {
            let frame = String::from_utf8_lossy(&self.buffer[self.cursor..]);
            parse_frame(&frame)
        };
        self.reset_buffer();

        match result? {
            Some(event) => Ok(vec![event]),
            None => Ok(Vec::new()),
        }
    }

    /// 按帧提取 `data:` 负载，用于非 Anthropic 协议（如 OpenAI）的流式响应。
    pub fn push_frames(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buffer.extend_from_slice(chunk);
        self.scan_pos = self.scan_pos.saturating_sub(3).max(self.cursor);
        self.drain_frames()
    }

    pub(crate) fn push_frames_with(
        &mut self,
        chunk: &[u8],
        mut on_payload: impl FnMut(&str) -> Result<(), ApiError>,
    ) -> Result<(), ApiError> {
        self.append_chunk(chunk)?;
        while let Some(range) = self.next_frame_range() {
            let frame = String::from_utf8_lossy(&self.buffer[range]);
            if let Some(payload) = data_payload(&frame) {
                on_payload(&payload)?;
            }
        }
        self.compact_buffer();
        Ok(())
    }

    /// 取出缓冲区里剩余的不完整帧（流结束时调用）。
    pub fn take_remaining_frames(&mut self) -> Vec<String> {
        if self.cursor >= self.buffer.len() {
            self.reset_buffer();
            return Vec::new();
        }
        let payload = data_payload(&String::from_utf8_lossy(&self.buffer[self.cursor..]));
        self.reset_buffer();
        payload.into_iter().collect()
    }

    fn append_chunk(&mut self, chunk: &[u8]) -> Result<(), ApiError> {
        let buffered = self.buffer.len().saturating_sub(self.cursor);
        if buffered.saturating_add(chunk.len()) > MAX_SSE_FRAME_BYTES {
            self.reset_buffer();
            return Err(ApiError::InvalidSseFrame("sse frame exceeds maximum size"));
        }
        self.buffer.extend_from_slice(chunk);
        // Back up by 3 bytes so a `\r\n\r\n` separator split across chunks is found.
        self.scan_pos = self.scan_pos.saturating_sub(3).max(self.cursor);
        Ok(())
    }

    fn drain_frames(&mut self) -> Vec<String> {
        let mut frames = Vec::new();
        while let Some(range) = self.next_frame_range() {
            let frame = String::from_utf8_lossy(&self.buffer[range]);
            if let Some(payload) = data_payload(&frame) {
                frames.push(payload);
            }
        }
        self.compact_buffer();
        frames
    }

    fn next_frame_range(&mut self) -> Option<Range<usize>> {
        let scan_start = self.scan_pos.max(self.cursor);
        if scan_start >= self.buffer.len() {
            return None;
        }
        let slice = &self.buffer[scan_start..];
        if let Some((offset, separator_len)) = find_frame_separator(slice) {
            let start = self.cursor;
            let end = scan_start + offset;
            self.cursor = end + separator_len;
            self.scan_pos = self.cursor;
            Some(start..end)
        } else {
            self.scan_pos = self.buffer.len();
            None
        }
    }

    fn reset_buffer(&mut self) {
        self.buffer.clear();
        if self.buffer.capacity() > MAX_RETAINED_BUFFER_CAPACITY {
            self.buffer.shrink_to(MAX_RETAINED_BUFFER_CAPACITY);
        }
        self.cursor = 0;
        self.scan_pos = 0;
    }

    fn compact_buffer(&mut self) {
        if self.cursor >= self.buffer.len() {
            self.reset_buffer();
        } else if self.cursor >= COMPACT_THRESHOLD_BYTES && self.cursor * 2 >= self.buffer.len() {
            self.buffer.drain(..self.cursor);
            self.scan_pos = self.scan_pos.saturating_sub(self.cursor);
            self.cursor = 0;
        }
    }
}

/// 单遍扫描缓冲区，返回最早出现的 `\n\n` 或 `\r\n\r\n` 分隔符位置与长度。
fn find_frame_separator(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut index = 0;
    while index + 1 < bytes.len() {
        if bytes[index] == b'\n' && bytes[index + 1] == b'\n' {
            return Some((index, 2));
        }
        if bytes[index] == b'\r'
            && index + 3 < bytes.len()
            && bytes[index + 1] == b'\n'
            && bytes[index + 2] == b'\r'
            && bytes[index + 3] == b'\n'
        {
            return Some((index, 4));
        }
        index += 1;
    }
    None
}

pub fn parse_frame(frame: &str) -> Result<Option<StreamEvent>, ApiError> {
    let trimmed = frame.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    let mut first_data: Option<&str> = None;
    let mut joined_data: Option<String> = None;
    let mut event_name: Option<&str> = None;

    for line in trimmed.lines() {
        if line.starts_with(':') {
            continue;
        }
        if let Some(name) = line.strip_prefix("event:") {
            event_name = Some(name.trim());
            continue;
        }
        if let Some(data) = line.strip_prefix("data:") {
            let value = data.trim_start();
            if let Some(joined) = &mut joined_data {
                joined.push('\n');
                joined.push_str(value);
            } else if let Some(first) = first_data {
                let mut combined = String::with_capacity(first.len() + 1 + value.len());
                combined.push_str(first);
                combined.push('\n');
                combined.push_str(value);
                joined_data = Some(combined);
            } else {
                first_data = Some(value);
            }
        }
    }

    if matches!(event_name, Some("ping")) {
        return Ok(None);
    }

    let payload: Cow<'_, str> = if let Some(joined) = joined_data {
        Cow::Owned(joined)
    } else if let Some(first) = first_data {
        Cow::Borrowed(first)
    } else {
        return Ok(None);
    };

    if payload == "[DONE]" {
        return Ok(None);
    }

    serde_json::from_str::<StreamEvent>(&payload)
        .map(Some)
        .map_err(ApiError::from)
}

/// 提取一帧中的 `data:` 负载，多行 data 会按 SSE 规范用换行拼接。
fn data_payload(frame: &str) -> Option<String> {
    let mut first_data: Option<&str> = None;
    let mut joined_data: Option<String> = None;
    for line in frame.trim().lines() {
        if line.starts_with(':') {
            continue;
        }
        if let Some(data) = line.strip_prefix("data:") {
            let value = data.trim_start();
            if let Some(joined) = &mut joined_data {
                joined.push('\n');
                joined.push_str(value);
            } else if let Some(first) = first_data {
                let mut combined = String::with_capacity(first.len() + 1 + value.len());
                combined.push_str(first);
                combined.push('\n');
                combined.push_str(value);
                joined_data = Some(combined);
            } else {
                first_data = Some(value);
            }
        }
    }
    joined_data.or_else(|| first_data.map(str::to_owned))
}

#[cfg(test)]
#[allow(clippy::assert_is_empty)]
mod tests {
    use super::{parse_frame, SseParser};
    use crate::types::{ContentBlockDelta, MessageDelta, OutputContentBlock, StreamEvent, Usage};

    #[test]
    fn parses_single_frame() {
        let frame = concat!(
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"Hi\"}}\n\n"
        );

        let event = parse_frame(frame).expect("frame should parse");
        assert_eq!(
            event,
            Some(StreamEvent::ContentBlockStart(
                crate::types::ContentBlockStartEvent {
                    index: 0,
                    content_block: OutputContentBlock::Text {
                        text: "Hi".to_string(),
                    },
                },
            ))
        );
    }

    #[test]
    fn parses_chunked_stream() {
        let mut parser = SseParser::new();
        let first = b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hel";
        let second = b"lo\"}}\n\n";

        assert!(parser
            .push(first)
            .expect("first chunk should buffer")
            .is_empty());
        let events = parser.push(second).expect("second chunk should parse");

        assert_eq!(
            events,
            vec![StreamEvent::ContentBlockDelta(
                crate::types::ContentBlockDeltaEvent {
                    index: 0,
                    delta: ContentBlockDelta::TextDelta {
                        text: "Hello".to_string(),
                    },
                }
            )]
        );
    }

    #[test]
    fn ignores_ping_and_done() {
        let mut parser = SseParser::new();
        let payload = concat!(
            ": keepalive\n",
            "event: ping\n",
            "data: {\"type\":\"ping\"}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"input_tokens\":1,\"output_tokens\":2}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n",
            "data: [DONE]\n\n"
        );

        let events = parser
            .push(payload.as_bytes())
            .expect("parser should succeed");
        assert_eq!(
            events,
            vec![
                StreamEvent::MessageDelta(crate::types::MessageDeltaEvent {
                    delta: MessageDelta {
                        stop_reason: Some("tool_use".to_string()),
                        stop_sequence: None,
                    },
                    usage: Usage {
                        input_tokens: 1,
                        cache_creation_input_tokens: 0,
                        cache_read_input_tokens: 0,
                        output_tokens: 2,
                    },
                }),
                StreamEvent::MessageStop(crate::types::MessageStopEvent {}),
            ]
        );
    }

    #[test]
    fn ignores_data_less_event_frames() {
        let frame = "event: ping\n\n";
        let event = parse_frame(frame).expect("frame without data should be ignored");
        assert_eq!(event, None);
    }

    #[test]
    fn parses_split_json_across_data_lines() {
        let frame = concat!(
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\n",
            "data: \"delta\":{\"type\":\"text_delta\",\"text\":\"Hello\"}}\n\n"
        );

        let event = parse_frame(frame).expect("frame should parse");
        assert_eq!(
            event,
            Some(StreamEvent::ContentBlockDelta(
                crate::types::ContentBlockDeltaEvent {
                    index: 0,
                    delta: ContentBlockDelta::TextDelta {
                        text: "Hello".to_string(),
                    },
                }
            ))
        );
    }

    #[test]
    fn parses_mixed_crlf_and_lf_frame_separators_in_order() {
        let mut parser = SseParser::new();
        let payload = concat!(
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"A\"}}\r\n\r\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"B\"}}\n\n",
        );

        let events = parser
            .push(payload.as_bytes())
            .expect("mixed separators should parse in order");
        assert_eq!(
            events,
            vec![
                StreamEvent::ContentBlockDelta(crate::types::ContentBlockDeltaEvent {
                    index: 0,
                    delta: ContentBlockDelta::TextDelta {
                        text: "A".to_string(),
                    },
                }),
                StreamEvent::ContentBlockDelta(crate::types::ContentBlockDeltaEvent {
                    index: 0,
                    delta: ContentBlockDelta::TextDelta {
                        text: "B".to_string(),
                    },
                }),
            ]
        );
    }

    #[test]
    fn parses_crlf_separator_split_byte_by_byte() {
        let mut parser = SseParser::new();
        let payload = "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Split\"}}\r\n\r\n";
        let mut events = Vec::new();
        for byte in payload.as_bytes() {
            events.extend(parser.push(&[*byte]).expect("byte chunk"));
        }
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn rejects_unterminated_oversized_frame() {
        let mut parser = SseParser::new();
        let chunk = vec![b'a'; 1024 * 1024];
        let mut rejected = false;
        for _ in 0..40 {
            if parser.push(&chunk).is_err() {
                rejected = true;
                break;
            }
        }
        assert!(rejected, "oversized frame must be rejected instead of OOM");
    }
}
