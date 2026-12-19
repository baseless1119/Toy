//! `OpenAI` Chat Completions 协议与 Anthropic Messages 协议之间的转换。
//!
//! 上层的 runtime、GUI、飞书桥接与 CLI 都只消费 Anthropic 的
//! [`MessageRequest`] / [`MessageResponse`] / [`StreamEvent`]，
//! 这里负责把请求改写成 `OpenAI` 格式，并把 `OpenAI` 的响应与 SSE 分片翻译回
//! Anthropic 结构，从而在不改动上层调用方的前提下接入 `OpenAI` 兼容服务。

use std::collections::HashMap;

use serde_json::{json, Map, Value};

use crate::error::ApiError;
use crate::types::{
    ContentBlockDelta, ContentBlockDeltaEvent, ContentBlockStartEvent, ContentBlockStopEvent,
    InputContentBlock, InputMessage, MessageDelta, MessageDeltaEvent, MessageRequest,
    MessageResponse, MessageStopEvent, OutputContentBlock, StreamEvent, SystemPrompt,
    ToolResultContentBlock, Usage,
};

/// 把 Anthropic 请求转换为 `OpenAI` Chat Completions 请求体。
#[cfg(test)]
#[must_use]
pub fn request_to_openai(request: &MessageRequest) -> Value {
    request_to_openai_with_stream(request, request.stream)
}

#[must_use]
pub(crate) fn request_to_openai_with_stream(request: &MessageRequest, stream: bool) -> Value {
    let mut messages = Vec::new();
    if let Some(system) = &request.system {
        let text = system_text(system);
        if !text.is_empty() {
            messages.push(json!({ "role": "system", "content": text }));
        }
    }
    for message in &request.messages {
        push_openai_messages(&mut messages, message);
    }

    let mut body = Map::new();
    body.insert("model".to_string(), json!(request.model));
    body.insert("max_tokens".to_string(), json!(request.max_tokens));
    body.insert("messages".to_string(), Value::Array(messages));
    if let Some(tools) = &request.tools {
        if !tools.is_empty() {
            body.insert(
                "tools".to_string(),
                Value::Array(
                    tools
                        .iter()
                        .map(|tool| {
                            json!({
                                "type": "function",
                                "function": {
                                    "name": tool.name,
                                    "description": tool.description,
                                    "parameters": tool.input_schema,
                                }
                            })
                        })
                        .collect(),
                ),
            );
        }
    }
    if let Some(choice) = &request.tool_choice {
        body.insert(
            "tool_choice".to_string(),
            match choice {
                crate::types::ToolChoice::Auto => json!("auto"),
                crate::types::ToolChoice::Any => json!("required"),
                crate::types::ToolChoice::Tool { name } => {
                    json!({ "type": "function", "function": { "name": name } })
                }
            },
        );
    }
    if stream {
        body.insert("stream".to_string(), json!(true));
    }
    if let Some(metadata) = &request.metadata {
        body.insert("metadata".to_string(), metadata.clone());
    }
    Value::Object(body)
}

fn system_text(system: &SystemPrompt) -> String {
    match system {
        SystemPrompt::Text(text) => text.clone(),
        SystemPrompt::Blocks(blocks) => blocks
            .iter()
            .map(|block| block.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n"),
    }
}

fn tool_result_text(content: &[ToolResultContentBlock]) -> String {
    content
        .iter()
        .map(|block| match block {
            ToolResultContentBlock::Text { text } => text.clone(),
            ToolResultContentBlock::Json { value } => value.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 把一条 Anthropic 消息拆成若干条 `OpenAI` 消息：
/// 文本与 `tool_calls` 走 assistant 消息，`tool_result` 走独立的 tool 消息。
fn push_openai_messages(out: &mut Vec<Value>, message: &InputMessage) {
    let mut texts = Vec::new();
    let mut tool_calls = Vec::new();
    let mut tool_results = Vec::new();

    for block in &message.content {
        match block {
            InputContentBlock::Text { text } => texts.push(text.clone()),
            InputContentBlock::ToolUse { id, name, input } => tool_calls.push(json!({
                "id": id,
                "type": "function",
                "function": {
                    "name": name,
                    "arguments": input.to_string(),
                }
            })),
            InputContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                let mut text = tool_result_text(content);
                if *is_error {
                    text = format!("[error] {text}");
                }
                tool_results.push(json!({
                    "role": "tool",
                    "tool_call_id": tool_use_id,
                    "content": text,
                }));
            }
        }
    }

    let text = texts.join("\n\n");
    if tool_calls.is_empty() {
        if !text.is_empty() {
            out.push(json!({ "role": message.role, "content": text }));
        }
    } else {
        let mut entry = Map::new();
        entry.insert("role".to_string(), json!("assistant"));
        if !text.is_empty() {
            entry.insert("content".to_string(), json!(text));
        }
        entry.insert("tool_calls".to_string(), Value::Array(tool_calls));
        out.push(Value::Object(entry));
    }
    out.extend(tool_results);
}

fn map_finish_reason(reason: &str) -> String {
    match reason {
        "tool_calls" | "function_call" => "tool_use".to_string(),
        "length" => "max_tokens".to_string(),
        "stop" => "end_turn".to_string(),
        other => other.to_string(),
    }
}

fn parse_openai_usage(usage_value: Option<&Value>) -> Usage {
    let prompt_tokens = usage_value
        .and_then(|usage| usage.get("prompt_tokens"))
        .and_then(Value::as_u64)
        .map_or(0, |tokens| u32::try_from(tokens).unwrap_or(u32::MAX));
    let cached_tokens = usage_value
        .and_then(|usage| usage.pointer("/prompt_tokens_details/cached_tokens"))
        .and_then(Value::as_u64)
        .map_or(0, |tokens| u32::try_from(tokens).unwrap_or(u32::MAX))
        .min(prompt_tokens);
    let output_tokens = usage_value
        .and_then(|usage| usage.get("completion_tokens"))
        .and_then(Value::as_u64)
        .map_or(0, |tokens| u32::try_from(tokens).unwrap_or(u32::MAX));
    Usage {
        input_tokens: prompt_tokens.saturating_sub(cached_tokens),
        cache_creation_input_tokens: 0,
        cache_read_input_tokens: cached_tokens,
        output_tokens,
    }
}

fn extract_inline_stream_error(value: &Value, raw: &str) -> Option<ApiError> {
    let error = value.get("error").filter(|error| !error.is_null())?;
    let (error_type, message) = match error {
        Value::Object(map) => (
            map.get("type").and_then(Value::as_str).map(str::to_string),
            map.get("message")
                .and_then(Value::as_str)
                .map_or_else(|| error.to_string(), str::to_string),
        ),
        Value::String(text) => (None, text.clone()),
        other => (None, other.to_string()),
    };
    let retryable = crate::classify::is_transient_error_message(&message);
    Some(ApiError::Api {
        status: reqwest::StatusCode::BAD_GATEWAY,
        error_type,
        message: Some(message),
        body: raw.to_string(),
        retryable,
    })
}

/// 把 `OpenAI` 的非流式响应转换为 Anthropic 的 [`MessageResponse`]。
#[must_use]
pub fn response_from_openai(value: &Value) -> MessageResponse {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("chatcmpl")
        .to_string();
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let choice = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first());
    let message = choice.and_then(|choice| choice.get("message"));

    let mut content = Vec::new();
    if let Some(text) = message
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
    {
        if !text.is_empty() {
            content.push(OutputContentBlock::Text {
                text: text.to_string(),
            });
        }
    }
    if let Some(tool_calls) = message
        .and_then(|message| message.get("tool_calls"))
        .and_then(Value::as_array)
    {
        for (index, call) in tool_calls.iter().enumerate() {
            let id = call
                .get("id")
                .and_then(Value::as_str)
                .map_or_else(|| format!("call_{index}"), str::to_string);
            let name = call
                .pointer("/function/name")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let arguments = call
                .pointer("/function/arguments")
                .and_then(Value::as_str)
                .unwrap_or("{}");
            let input = serde_json::from_str(arguments)
                .unwrap_or_else(|_| Value::String(arguments.to_string()));
            content.push(OutputContentBlock::ToolUse { id, name, input });
        }
    }

    let stop_reason = choice
        .and_then(|choice| choice.get("finish_reason"))
        .and_then(Value::as_str)
        .map(map_finish_reason);
    let usage = parse_openai_usage(value.get("usage"));

    MessageResponse {
        id,
        kind: "message".to_string(),
        role: "assistant".to_string(),
        content,
        model,
        stop_reason,
        stop_sequence: None,
        usage,
        request_id: None,
    }
}

/// 把 `OpenAI` 的流式分片翻译成 Anthropic 的 [`StreamEvent`] 序列。
#[derive(Debug, Default)]
pub struct OpenAiStreamTranslator {
    next_index: u32,
    text_block: Option<u32>,
    tool_blocks: HashMap<u64, u32>,
    open_blocks: Vec<u32>,
    stop_reason: Option<String>,
    saw_tool: bool,
    input_tokens: u32,
    cache_read_input_tokens: u32,
    output_tokens: u32,
    finished: bool,
}

impl OpenAiStreamTranslator {
    /// 处理一个 SSE data 负载，返回对应的 Anthropic 事件。
    pub fn push(&mut self, data: &str) -> Result<Vec<StreamEvent>, ApiError> {
        let data = data.trim();
        if data.is_empty() {
            return Ok(Vec::new());
        }
        if data == "[DONE]" {
            return Ok(self.finish());
        }

        let value: Value = serde_json::from_str(data)?;
        if let Some(err) = extract_inline_stream_error(&value, data) {
            return Err(err);
        }
        let mut events = Vec::new();

        if let Some(usage) = value.get("usage").filter(|usage| !usage.is_null()) {
            let parsed = parse_openai_usage(Some(usage));
            self.input_tokens = parsed.input_tokens;
            self.cache_read_input_tokens = parsed.cache_read_input_tokens;
            self.output_tokens = parsed.output_tokens;
        }

        if let Some(choice) = value
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|choices| choices.first())
        {
            if let Some(delta) = choice.get("delta") {
                if let Some(text) = delta.get("content").and_then(Value::as_str) {
                    if !text.is_empty() {
                        if let Some(start) = self.ensure_text_block() {
                            events.push(start);
                        }
                        events.push(StreamEvent::ContentBlockDelta(ContentBlockDeltaEvent {
                            index: self.text_block.unwrap_or(0),
                            delta: ContentBlockDelta::TextDelta {
                                text: text.to_string(),
                            },
                        }));
                    }
                }
                if let Some(tool_calls) = delta.get("tool_calls").and_then(Value::as_array) {
                    for (order, call) in tool_calls.iter().enumerate() {
                        let key = call
                            .get("index")
                            .and_then(Value::as_u64)
                            .unwrap_or(order as u64);
                        let block = if let Some(index) = self.tool_blocks.get(&key) {
                            *index
                        } else {
                            let index = self.next_index;
                            self.next_index += 1;
                            self.tool_blocks.insert(key, index);
                            self.open_blocks.push(index);
                            self.saw_tool = true;
                            events.push(StreamEvent::ContentBlockStart(ContentBlockStartEvent {
                                index,
                                content_block: OutputContentBlock::ToolUse {
                                    id: call
                                        .get("id")
                                        .and_then(Value::as_str)
                                        .map_or_else(|| format!("call_{index}"), str::to_string),
                                    name: call
                                        .pointer("/function/name")
                                        .and_then(Value::as_str)
                                        .unwrap_or("tool")
                                        .to_string(),
                                    input: json!({}),
                                },
                            }));
                            index
                        };
                        if let Some(arguments) =
                            call.pointer("/function/arguments").and_then(Value::as_str)
                        {
                            if !arguments.is_empty() {
                                events.push(StreamEvent::ContentBlockDelta(
                                    ContentBlockDeltaEvent {
                                        index: block,
                                        delta: ContentBlockDelta::InputJsonDelta {
                                            partial_json: arguments.to_string(),
                                        },
                                    },
                                ));
                            }
                        }
                    }
                }
            }
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                self.stop_reason = Some(reason.to_string());
                // Close content blocks immediately, but defer MessageDelta/MessageStop
                // until `[DONE]` or stream EOF so trailing `include_usage` chunks are kept.
                for index in std::mem::take(&mut self.open_blocks) {
                    events.push(StreamEvent::ContentBlockStop(ContentBlockStopEvent {
                        index,
                    }));
                }
            }
        }

        Ok(events)
    }

    /// 结束翻译，补齐内容块结束、用量与消息结束事件。
    pub fn finish(&mut self) -> Vec<StreamEvent> {
        if self.finished {
            return Vec::new();
        }
        self.finished = true;

        let mut events = Vec::new();
        for index in std::mem::take(&mut self.open_blocks) {
            events.push(StreamEvent::ContentBlockStop(ContentBlockStopEvent {
                index,
            }));
        }
        let stop_reason = match self.stop_reason.as_deref() {
            Some(reason) => map_finish_reason(reason),
            None if self.saw_tool => "tool_use".to_string(),
            None => "end_turn".to_string(),
        };
        events.push(StreamEvent::MessageDelta(MessageDeltaEvent {
            delta: MessageDelta {
                stop_reason: Some(stop_reason),
                stop_sequence: None,
            },
            usage: Usage {
                input_tokens: self.input_tokens,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: self.cache_read_input_tokens,
                output_tokens: self.output_tokens,
            },
        }));
        events.push(StreamEvent::MessageStop(MessageStopEvent {}));
        events
    }

    fn ensure_text_block(&mut self) -> Option<StreamEvent> {
        if self.text_block.is_some() {
            return None;
        }
        let index = self.next_index;
        self.next_index += 1;
        self.text_block = Some(index);
        self.open_blocks.push(index);
        Some(StreamEvent::ContentBlockStart(ContentBlockStartEvent {
            index,
            content_block: OutputContentBlock::Text {
                text: String::new(),
            },
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::{request_to_openai, response_from_openai, OpenAiStreamTranslator};
    use crate::types::{
        InputContentBlock, InputMessage, MessageRequest, OutputContentBlock, StreamEvent,
        ToolChoice, ToolDefinition, Usage,
    };
    use serde_json::json;

    fn sample_request(stream: bool) -> MessageRequest {
        MessageRequest {
            model: "glm-5.3-flash".to_string(),
            max_tokens: 128,
            messages: vec![
                InputMessage::user_text("你好"),
                InputMessage {
                    role: "assistant".to_string(),
                    content: vec![
                        InputContentBlock::Text {
                            text: "我来看看".to_string(),
                        },
                        InputContentBlock::ToolUse {
                            id: "call_1".to_string(),
                            name: "read_file".to_string(),
                            input: json!({ "path": "a.txt" }),
                        },
                    ],
                },
                InputMessage::user_tool_result("call_1", "内容", false),
            ],
            system: None,
            tools: Some(vec![ToolDefinition {
                name: "read_file".to_string(),
                description: Some("读取文件".to_string()),
                input_schema: json!({ "type": "object" }),
                cache_control: None,
            }]),
            tool_choice: Some(ToolChoice::Auto),
            stream,
            metadata: None,
        }
    }

    #[test]
    fn request_converts_messages_tools_and_tool_results() {
        let body = request_to_openai(&sample_request(false));
        assert_eq!(body["model"], json!("glm-5.3-flash"));
        assert!(body.get("stream").is_none());
        assert_eq!(body["messages"][0]["role"], json!("user"));
        assert_eq!(body["messages"][1]["tool_calls"][0]["id"], json!("call_1"));
        assert_eq!(
            body["messages"][2],
            json!({ "role": "tool", "tool_call_id": "call_1", "content": "内容" })
        );
        assert_eq!(body["tools"][0]["function"]["name"], json!("read_file"));
        assert_eq!(body["tool_choice"], json!("auto"));
    }

    #[test]
    fn response_converts_text_and_tool_calls() {
        let response = response_from_openai(&json!({
            "id": "chatcmpl-1",
            "model": "glm-5.3-flash",
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": "好的",
                    "tool_calls": [{
                        "id": "call_9",
                        "type": "function",
                        "function": { "name": "bash", "arguments": "{\"cmd\":\"ls\"}" }
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 4 }
        }));
        assert_eq!(response.stop_reason.as_deref(), Some("tool_use"));
        assert_eq!(response.usage.total_tokens(), 14);
        assert_eq!(
            response.content[0],
            OutputContentBlock::Text {
                text: "好的".to_string()
            }
        );
        assert_eq!(
            response.content[1],
            OutputContentBlock::ToolUse {
                id: "call_9".to_string(),
                name: "bash".to_string(),
                input: json!({ "cmd": "ls" }),
            }
        );
    }

    #[test]
    fn stream_translates_text_and_tool_calls() {
        let mut translator = OpenAiStreamTranslator::default();
        let mut events = Vec::new();
        events.extend(
            translator
                .push(r#"{"choices":[{"index":0,"delta":{"content":"Hi"}}]}"#)
                .expect("text chunk"),
        );
        events.extend(
            translator
                .push(
                    r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"bash","arguments":"{\"cmd\":"}}]}}]}"#,
                )
                .expect("tool start"),
        );
        events.extend(
            translator
                .push(
                    r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"ls\"}"}}]},"finish_reason":"tool_calls"}]}"#,
                )
                .expect("tool end"),
        );
        events.extend(translator.finish());

        assert_eq!(
            events[0],
            StreamEvent::ContentBlockStart(crate::types::ContentBlockStartEvent {
                index: 0,
                content_block: OutputContentBlock::Text {
                    text: String::new()
                },
            })
        );
        assert!(matches!(
            &events[1],
            StreamEvent::ContentBlockDelta(delta)
                if delta.index == 0
                    && delta.delta
                        == crate::types::ContentBlockDelta::TextDelta {
                            text: "Hi".to_string()
                        }
        ));
        assert!(events.iter().any(|event| matches!(
            event,
            StreamEvent::ContentBlockStop(stop) if stop.index == 1
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            StreamEvent::MessageDelta(delta)
                if delta.delta.stop_reason.as_deref() == Some("tool_use")
        )));
        assert!(events
            .iter()
            .any(|event| matches!(event, StreamEvent::MessageStop(_))));
    }

    #[test]
    fn stream_finishes_without_finish_reason() {
        let mut translator = OpenAiStreamTranslator::default();
        translator
            .push(r#"{"choices":[{"index":0,"delta":{"content":"ok"}}]}"#)
            .expect("text chunk");
        let events = translator.finish();
        assert!(events.iter().any(|event| matches!(
            event,
            StreamEvent::MessageDelta(delta)
                if delta.usage == Usage {
                    input_tokens: 0,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                    output_tokens: 0,
                }
        )));
        assert!(translator.finish().is_empty(), "finish 只能输出一次");
    }

    #[test]
    fn stream_preserves_trailing_usage_chunk_after_finish_reason() {
        let mut translator = OpenAiStreamTranslator::default();
        let mut events = Vec::new();
        events.extend(
            translator
                .push(r#"{"choices":[{"index":0,"delta":{"content":"Hi"}}]}"#)
                .expect("text"),
        );
        events.extend(
            translator
                .push(r#"{"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#)
                .expect("finish_reason"),
        );
        events.extend(
            translator
                .push(r#"{"choices":[],"usage":{"prompt_tokens":42,"completion_tokens":7}}"#)
                .expect("trailing usage"),
        );
        events.extend(translator.push("[DONE]").expect("done"));
        assert!(events.iter().any(|event| matches!(
            event,
            StreamEvent::MessageDelta(delta)
                if delta.delta.stop_reason.as_deref() == Some("end_turn")
                    && delta.usage.input_tokens == 42
                    && delta.usage.output_tokens == 7
        )));
    }

    #[test]
    fn maps_cached_prompt_tokens_and_rejects_inline_sse_errors() {
        let non_stream = response_from_openai(&json!({
            "id": "chatcmpl-1",
            "model": "gpt-6.2-sol",
            "choices": [{ "message": { "role": "assistant", "content": "ok" }, "finish_reason": "stop" }],
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 20,
                "prompt_tokens_details": { "cached_tokens": 60 }
            }
        }));
        assert_eq!(non_stream.usage.input_tokens, 40);
        assert_eq!(non_stream.usage.cache_read_input_tokens, 60);
        assert_eq!(non_stream.usage.output_tokens, 20);

        let mut translator = OpenAiStreamTranslator::default();
        let err = translator
            .push(r#"{"error":{"type":"overloaded_error","message":"upstream overloaded"}}"#)
            .expect_err("inline error must fail");
        assert!(err.is_retryable());
        assert!(err.to_string().contains("upstream overloaded"));

        let mut stream = OpenAiStreamTranslator::default();
        let _ = stream
            .push(
                r#"{"choices":[],"usage":{"prompt_tokens":200,"completion_tokens":15,"prompt_tokens_details":{"cached_tokens":150}}}"#,
            )
            .expect("cached usage chunk");
        let events = stream.push("[DONE]").expect("done");
        assert!(events.iter().any(|event| matches!(
            event,
            StreamEvent::MessageDelta(delta)
                if delta.usage.input_tokens == 50
                    && delta.usage.cache_read_input_tokens == 150
                    && delta.usage.output_tokens == 15
        )));
    }
}
