//! 把 Anthropic 结构的整段对话转换成网关 v2 协议的请求体。
//!
//! v2 客户端不再自行维护“已确认前缀”：每一轮都提交整段规范化消息的
//! 64 位十六进制指纹和配置指纹，由网关判断缓存命中、增量后缀或整段重放。
//! 只有未提交的消息后缀会进入 `/v2/turn`，历史编辑、分支、压缩和配置
//! 变化都由网关的 rebase 处理。

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::error::ApiError;
use crate::types::{
    InputContentBlock, InputMessage, MessageRequest, MessageResponse, OutputContentBlock,
    SystemPrompt, ToolDefinition, ToolResultContentBlock, Usage,
};

/// 一轮对话在 `/v2/context` 与 `/v2/turn` 之间共享的规范化输入。
#[derive(Debug)]
pub(crate) struct Prepared {
    model: String,
    hashes: Vec<String>,
    config_hash: String,
    request_id: String,
    messages: Vec<Value>,
    instructions: Option<String>,
    tools: Vec<Value>,
}

impl Prepared {
    pub(crate) fn model(&self) -> &str {
        &self.model
    }

    pub(crate) fn context_body(&self, session_id: &str) -> Value {
        json!({
            "sessionId": session_id,
            "hashes": self.hashes,
            "configHash": self.config_hash,
            "requestId": self.request_id,
        })
    }

    pub(crate) fn turn_body(
        &self,
        session_id: &str,
        plan: &ContextPlan,
    ) -> Result<Value, ApiError> {
        let start = plan.start_index;
        if start > self.messages.len() {
            return Err(ApiError::Gateway(
                "gateway requested a suffix beyond the transcript".to_string(),
            ));
        }
        let mut body = Map::new();
        body.insert("sessionId".to_string(), json!(session_id));
        body.insert("requestId".to_string(), json!(self.request_id));
        body.insert("hashes".to_string(), json!(self.hashes));
        body.insert("revision".to_string(), json!(plan.revision));
        body.insert("messages".to_string(), json!(self.messages[start..]));
        if let Some(instructions) = &self.instructions {
            body.insert("instructions".to_string(), json!(instructions));
        }
        body.insert("tools".to_string(), json!(self.tools));
        Ok(Value::Object(body))
    }
}

/// `/v2/context` 的响应：命中缓存时直接携带上一轮结果，否则给出待发送后缀。
#[derive(Debug, Deserialize)]
pub(crate) struct ContextPlan {
    protocol: u32,
    #[serde(default)]
    pub(crate) cached: Option<Value>,
    #[serde(default, rename = "startIndex")]
    pub(crate) start_index: usize,
    #[serde(default)]
    pub(crate) revision: String,
}

pub(crate) fn parse_context_plan(value: Value) -> Result<ContextPlan, ApiError> {
    let plan: ContextPlan =
        serde_json::from_value(value).map_err(|error| ApiError::Gateway(error.to_string()))?;
    if plan.protocol != 2 {
        return Err(ApiError::Gateway(format!(
            "update the Codex gateway before using Toy: /v2/context reported protocol {}",
            plan.protocol
        )));
    }
    Ok(plan)
}

/// 校验一轮请求并生成指纹。校验失败时不会发出任何网络请求。
pub(crate) fn prepare(session_id: &str, request: &MessageRequest) -> Result<Prepared, ApiError> {
    if session_id.trim().is_empty() {
        return Err(ApiError::Gateway(
            "nonempty session identity required".to_string(),
        ));
    }
    if request
        .tool_choice
        .as_ref()
        .is_some_and(|choice| !matches!(choice, crate::types::ToolChoice::Auto))
    {
        return Err(ApiError::Gateway(
            "codex gateway does not support forced tool_choice".to_string(),
        ));
    }
    let latest = request.messages.last().ok_or_else(|| {
        ApiError::Gateway("messages must contain at least one user message".to_string())
    })?;
    if latest.role != "user" || latest.content.is_empty() {
        return Err(ApiError::Gateway(
            "codex gateway expects the latest message to be a user message or tool result"
                .to_string(),
        ));
    }

    let messages = normalize_transcript(&request.messages)?;
    let hashes = messages.iter().map(digest).collect::<Vec<_>>();
    let instructions = system_text(request.system.as_ref());
    let tools = gateway_tools(request.tools.as_deref());

    let mut config = Map::new();
    if let Some(instructions) = &instructions {
        config.insert("instructions".to_string(), json!(instructions));
    }
    config.insert("tools".to_string(), json!(tools));
    let config_hash = digest(&Value::Object(config));

    // 同一份对话与配置得到同一个 requestId，这样网络失败后重试可以命中
    // 网关上一轮已提交的结果，而不会重复执行。
    let request_id = format!(
        "ctx:{}",
        digest(&json!({
            "sessionId": session_id,
            "hashes": hashes,
            "configHash": config_hash,
        }))
    );

    Ok(Prepared {
        model: request.model.clone(),
        hashes,
        config_hash,
        request_id,
        messages,
        instructions,
        tools,
    })
}

fn system_text(system: Option<&SystemPrompt>) -> Option<String> {
    match system {
        Some(SystemPrompt::Text(text)) if !text.is_empty() => Some(text.clone()),
        Some(SystemPrompt::Blocks(blocks)) => {
            let joined = blocks
                .iter()
                .map(|block| block.text.as_str())
                .collect::<Vec<_>>()
                .join("\n\n");
            (!joined.is_empty()).then_some(joined)
        }
        _ => None,
    }
}

/// 转成网关的 Pi 风格消息：工具结果脱离 user 消息成为独立的 `toolResult`。
fn normalize_transcript(messages: &[InputMessage]) -> Result<Vec<Value>, ApiError> {
    let mut out = Vec::with_capacity(messages.len());
    let mut pending: HashMap<String, String> = HashMap::new();
    for message in messages {
        match message.role.as_str() {
            "user" => normalize_user(message, &mut pending, &mut out)?,
            "assistant" => normalize_assistant(message, &mut pending, &mut out)?,
            role => {
                return Err(ApiError::Gateway(format!(
                    "unsupported transcript role: {role}"
                )));
            }
        }
    }
    if let Some((call_id, _)) = pending.iter().next() {
        return Err(ApiError::Gateway(format!(
            "unfinished tool call in transcript: {call_id}"
        )));
    }
    Ok(out)
}

fn normalize_user(
    message: &InputMessage,
    pending: &mut HashMap<String, String>,
    out: &mut Vec<Value>,
) -> Result<(), ApiError> {
    let mut texts = Vec::new();
    for block in &message.content {
        match block {
            InputContentBlock::Text { text } => texts.push(text.clone()),
            InputContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                let name = pending.remove(tool_use_id).ok_or_else(|| {
                    ApiError::Gateway(format!("orphan or duplicate tool result: {tool_use_id}"))
                })?;
                out.push(json!({
                    "role": "toolResult",
                    "content": tool_result_content(content),
                    "toolCallId": tool_use_id,
                    "toolName": name,
                    "isError": is_error,
                }));
            }
            InputContentBlock::ToolUse { .. } => {
                return Err(ApiError::Gateway(
                    "tool_use blocks are only valid in assistant messages".to_string(),
                ));
            }
        }
    }
    if !texts.is_empty() {
        out.push(json!({
            "role": "user",
            "content": texts
                .into_iter()
                .map(|text| json!({ "type": "text", "text": text }))
                .collect::<Vec<_>>(),
        }));
    }
    Ok(())
}

fn normalize_assistant(
    message: &InputMessage,
    pending: &mut HashMap<String, String>,
    out: &mut Vec<Value>,
) -> Result<(), ApiError> {
    let mut parts = Vec::new();
    for block in &message.content {
        match block {
            InputContentBlock::Text { text } => {
                parts.push(json!({ "type": "text", "text": text }));
            }
            InputContentBlock::ToolUse { id, name, input } => {
                if id.trim().is_empty() || name.trim().is_empty() || !input.is_object() {
                    return Err(ApiError::Gateway(
                        "invalid tool call in transcript".to_string(),
                    ));
                }
                if pending.insert(id.clone(), name.clone()).is_some() {
                    return Err(ApiError::Gateway(format!("duplicate tool call id: {id}")));
                }
                parts.push(json!({
                    "type": "toolCall",
                    "id": id,
                    "name": name,
                    "arguments": input,
                }));
            }
            InputContentBlock::ToolResult { .. } => {
                return Err(ApiError::Gateway(
                    "tool_result blocks are only valid in user messages".to_string(),
                ));
            }
        }
    }
    out.push(json!({ "role": "assistant", "content": parts }));
    Ok(())
}

fn tool_result_content(blocks: &[ToolResultContentBlock]) -> Vec<Value> {
    blocks
        .iter()
        .map(|block| match block {
            ToolResultContentBlock::Text { text } => json!({ "type": "text", "text": text }),
            ToolResultContentBlock::Json { value } => {
                json!({ "type": "text", "text": value.to_string() })
            }
        })
        .collect()
}

fn gateway_tools(tools: Option<&[ToolDefinition]>) -> Vec<Value> {
    tools
        .unwrap_or_default()
        .iter()
        .map(|tool| {
            let mut entry = Map::new();
            entry.insert("name".to_string(), json!(tool.name));
            if let Some(description) = &tool.description {
                entry.insert("description".to_string(), json!(description));
            }
            entry.insert("parameters".to_string(), tool.input_schema.clone());
            Value::Object(entry)
        })
        .collect()
}

/// 对按 key 排序的紧凑 JSON 取 SHA-256，得到与网关约定的 64 位十六进制指纹。
/// 直接流式写入摘要器，避免为整段历史克隆整棵 `serde_json::Value` 树及中间字节缓冲区。
fn digest(value: &Value) -> String {
    use std::fmt::Write as _;

    struct Sha256Writer(Sha256);

    impl std::io::Write for Sha256Writer {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.update(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn write_canonical(writer: &mut Sha256Writer, value: &Value) {
        use std::io::Write as _;
        match value {
            Value::Object(map) => {
                let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
                keys.sort_unstable();
                let _ = writer.write_all(b"{");
                for (index, key) in keys.into_iter().enumerate() {
                    if index > 0 {
                        let _ = writer.write_all(b",");
                    }
                    let _ = serde_json::to_writer(&mut *writer, key);
                    let _ = writer.write_all(b":");
                    write_canonical(writer, &map[key]);
                }
                let _ = writer.write_all(b"}");
            }
            Value::Array(items) => {
                let _ = writer.write_all(b"[");
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        let _ = writer.write_all(b",");
                    }
                    write_canonical(writer, item);
                }
                let _ = writer.write_all(b"]");
            }
            other => {
                let _ = serde_json::to_writer(&mut *writer, other);
            }
        }
    }

    let mut hasher = Sha256Writer(Sha256::new());
    write_canonical(&mut hasher, value);
    let mut fingerprint = String::with_capacity(64);
    for byte in hasher.0.finalize() {
        let _ = write!(fingerprint, "{byte:02x}");
    }
    fingerprint
}

#[derive(Debug, Deserialize)]
struct TurnResponse {
    #[serde(default, rename = "threadId")]
    thread_id: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    tool: Option<TurnTool>,
    #[serde(default)]
    usage: Option<TurnUsage>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TurnTool {
    #[serde(rename = "callId")]
    call_id: String,
    name: String,
    #[serde(default)]
    arguments: Value,
}

#[derive(Debug, Default, Deserialize)]
struct TurnUsage {
    #[serde(default, rename = "inputTokens")]
    input: u64,
    #[serde(default, rename = "cachedInputTokens")]
    cached_input: u64,
    #[serde(default, rename = "cacheWriteInputTokens")]
    cache_write_input: u64,
    #[serde(default, rename = "outputTokens")]
    output: u64,
}

/// 把网关 `/v2/turn`（或缓存命中）的响应转换成 Anthropic 结构的完整消息。
pub(crate) fn response_from_turn(
    value: Value,
    model: &str,
    session_id: &str,
) -> Result<MessageResponse, ApiError> {
    let turn: TurnResponse =
        serde_json::from_value(value).map_err(|error| ApiError::Gateway(error.to_string()))?;
    if let Some(error) = turn.error {
        return Err(ApiError::Gateway(error));
    }

    if turn
        .thread_id
        .as_ref()
        .is_some_and(|id| id.trim().is_empty())
    {
        return Err(ApiError::Gateway(
            "empty remote thread identity".to_string(),
        ));
    }
    let mut content = Vec::new();
    if let Some(text) = turn.text.filter(|text| !text.is_empty()) {
        content.push(OutputContentBlock::Text { text });
    }
    let has_tool = turn.tool.is_some();
    if let Some(tool) = turn.tool {
        if tool.call_id.trim().is_empty()
            || tool.name.trim().is_empty()
            || (!tool.arguments.is_null() && !tool.arguments.is_object())
        {
            return Err(ApiError::Gateway(
                "invalid remote tool identity or arguments".to_string(),
            ));
        }
        content.push(OutputContentBlock::ToolUse {
            id: tool.call_id,
            name: tool.name,
            input: match tool.arguments {
                Value::Null => json!({}),
                arguments => arguments,
            },
        });
    }

    if content.is_empty() {
        return Err(ApiError::Gateway(
            "empty or unsupported gateway response".to_string(),
        ));
    }
    let usage = turn.usage.unwrap_or_default();
    let uncached = usage
        .input
        .saturating_sub(usage.cached_input.saturating_add(usage.cache_write_input));
    let total = u128::from(uncached)
        + u128::from(usage.cached_input)
        + u128::from(usage.cache_write_input)
        + u128::from(usage.output);
    if total > u128::from(u32::MAX) {
        return Err(ApiError::Gateway(
            "usage exceeds supported runtime accounting range".to_string(),
        ));
    }
    let cache_read = to_u32(usage.cached_input);
    let cache_write = to_u32(usage.cache_write_input);
    let input = to_u32(uncached);

    Ok(MessageResponse {
        id: turn.thread_id.unwrap_or_else(|| session_id.to_string()),
        kind: "message".to_string(),
        role: "assistant".to_string(),
        content,
        model: model.to_string(),
        stop_reason: Some(if has_tool { "tool_use" } else { "end_turn" }.to_string()),
        stop_sequence: None,
        usage: Usage {
            input_tokens: input,
            cache_creation_input_tokens: cache_write,
            cache_read_input_tokens: cache_read,
            output_tokens: to_u32(usage.output),
        },
        request_id: None,
    })
}

fn to_u32(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{digest, parse_context_plan, prepare, response_from_turn};
    use crate::types::{
        InputContentBlock, InputMessage, MessageRequest, OutputContentBlock, SystemPrompt,
        ToolDefinition, ToolResultContentBlock,
    };

    fn request(messages: Vec<InputMessage>) -> MessageRequest {
        MessageRequest {
            model: "codex-app-server".to_string(),
            max_tokens: 1024,
            messages,
            system: Some(SystemPrompt::Text("Be terse.".to_string())),
            tools: Some(vec![ToolDefinition {
                name: "read_file".to_string(),
                description: Some("Read a file".to_string()),
                input_schema: json!({"type": "object"}),
                cache_control: None,
            }]),
            tool_choice: None,
            stream: false,
            metadata: None,
        }
    }

    fn user_message(latest: InputMessage) -> MessageRequest {
        request(vec![InputMessage::user_text("earlier turn"), latest])
    }

    #[test]
    fn prepare_fingerprints_transcript_and_configuration() {
        let prepared = prepare("session-1", &user_message(InputMessage::user_text("hello")))
            .expect("prepared");

        assert_eq!(prepared.messages.len(), 2);
        assert_eq!(
            prepared.messages[1],
            json!({"role": "user", "content": [{"type": "text", "text": "hello"}]})
        );
        assert_eq!(prepared.hashes.len(), 2);
        assert!(prepared
            .hashes
            .iter()
            .all(|hash| hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit())));
        assert_eq!(prepared.hashes[1], digest(&prepared.messages[1]));
        assert_eq!(prepared.instructions.as_deref(), Some("Be terse."));
        assert_eq!(prepared.tools[0]["name"], json!("read_file"));
        assert_eq!(prepared.tools[0]["parameters"], json!({"type": "object"}));
        assert!(prepared.request_id.starts_with("ctx:"));

        let plan = parse_context_plan(json!({
            "protocol": 2,
            "startIndex": 1,
            "revision": "rev-1",
        }))
        .expect("plan");
        let context = prepared.context_body("session-1");
        assert_eq!(context["sessionId"], json!("session-1"));
        assert_eq!(context["hashes"], json!(prepared.hashes));
        assert_eq!(context["configHash"], json!(prepared.config_hash));
        assert_eq!(context["requestId"], json!(prepared.request_id));

        let turn = prepared.turn_body("session-1", &plan).expect("turn");
        assert_eq!(turn["revision"], json!("rev-1"));
        assert_eq!(turn["messages"].as_array().expect("messages").len(), 1);
        assert_eq!(turn["messages"][0]["content"][0]["text"], json!("hello"));
        assert_eq!(turn["instructions"], json!("Be terse."));
        assert_eq!(turn["tools"][0]["name"], json!("read_file"));
    }

    #[test]
    fn request_id_is_stable_for_identical_turns_and_changes_with_edits() {
        let first =
            prepare("session-1", &user_message(InputMessage::user_text("hello"))).expect("first");
        let repeat =
            prepare("session-1", &user_message(InputMessage::user_text("hello"))).expect("repeat");
        let edited = prepare(
            "session-1",
            &user_message(InputMessage::user_text("hello!")),
        )
        .expect("edited");
        assert_eq!(first.request_id, repeat.request_id);
        assert_ne!(first.request_id, edited.request_id);
        assert_ne!(
            first.request_id,
            prepare("session-2", &user_message(InputMessage::user_text("hello")))
                .expect("other session")
                .request_id
        );
    }

    #[test]
    fn tool_results_become_standalone_messages() {
        let request = request(vec![
            InputMessage {
                role: "assistant".to_string(),
                content: vec![InputContentBlock::ToolUse {
                    id: "call-9".to_string(),
                    name: "read_file".to_string(),
                    input: json!({"path": "a.txt"}),
                }],
            },
            InputMessage {
                role: "user".to_string(),
                content: vec![InputContentBlock::ToolResult {
                    tool_use_id: "call-9".to_string(),
                    content: vec![ToolResultContentBlock::Text {
                        text: "file contents".to_string(),
                    }],
                    is_error: true,
                }],
            },
        ]);
        let prepared = prepare("session-1", &request).expect("prepared");

        assert_eq!(prepared.messages.len(), 2);
        assert_eq!(prepared.messages[0]["role"], json!("assistant"));
        assert_eq!(
            prepared.messages[0]["content"][0]["type"],
            json!("toolCall")
        );
        assert_eq!(prepared.messages[0]["content"][0]["id"], json!("call-9"));
        assert_eq!(
            prepared.messages[0]["content"][0]["arguments"],
            json!({"path": "a.txt"})
        );
        assert_eq!(prepared.messages[1]["role"], json!("toolResult"));
        assert_eq!(prepared.messages[1]["toolCallId"], json!("call-9"));
        assert_eq!(prepared.messages[1]["toolName"], json!("read_file"));
        assert_eq!(prepared.messages[1]["isError"], json!(true));
        assert_eq!(prepared.messages[1]["content"][0]["type"], json!("text"));
        assert_eq!(
            prepared.messages[1]["content"][0]["text"],
            json!("file contents")
        );
        assert!(prepared.instructions.is_some());
    }

    #[test]
    fn text_and_multiple_tool_results_split_into_separate_messages() {
        let result = |id: &str| InputContentBlock::ToolResult {
            tool_use_id: id.to_string(),
            content: vec![ToolResultContentBlock::Text {
                text: "ok".to_string(),
            }],
            is_error: false,
        };
        let request = request(vec![
            InputMessage {
                role: "assistant".to_string(),
                content: vec![
                    InputContentBlock::ToolUse {
                        id: "a".to_string(),
                        name: "read_file".to_string(),
                        input: json!({}),
                    },
                    InputContentBlock::ToolUse {
                        id: "b".to_string(),
                        name: "read_file".to_string(),
                        input: json!({}),
                    },
                ],
            },
            InputMessage {
                role: "user".to_string(),
                content: vec![
                    result("a"),
                    result("b"),
                    InputContentBlock::Text {
                        text: "next".to_string(),
                    },
                ],
            },
        ]);
        let prepared = prepare("session-1", &request).expect("prepared");

        assert_eq!(prepared.messages.len(), 4);
        assert_eq!(prepared.messages[1]["role"], json!("toolResult"));
        assert_eq!(prepared.messages[2]["role"], json!("toolResult"));
        assert_eq!(prepared.messages[3]["role"], json!("user"));
        assert_eq!(prepared.messages[3]["content"][0]["text"], json!("next"));
    }

    #[test]
    fn orphan_and_unfinished_tool_calls_are_rejected() {
        let orphan = request(vec![InputMessage::user_tool_result(
            "old-call", "ok", false,
        )]);
        assert!(prepare("session-1", &orphan)
            .expect_err("orphan")
            .to_string()
            .contains("orphan"));

        let unfinished = request(vec![
            InputMessage {
                role: "assistant".to_string(),
                content: vec![InputContentBlock::ToolUse {
                    id: "call-9".to_string(),
                    name: "read_file".to_string(),
                    input: json!({}),
                }],
            },
            InputMessage::user_text("next"),
        ]);
        assert!(prepare("session-1", &unfinished)
            .expect_err("unfinished")
            .to_string()
            .contains("unfinished"));
    }

    #[test]
    fn identity_choices_and_plans_are_validated() {
        assert!(prepare(" ", &user_message(InputMessage::user_text("hi"))).is_err());
        let mut forced = user_message(InputMessage::user_text("hi"));
        forced.tool_choice = Some(crate::types::ToolChoice::Any);
        assert!(prepare("s", &forced).is_err());
        assert!(prepare("s", &request(vec![])).is_err());
        assert!(parse_context_plan(json!({"protocol": 1})).is_err());
        assert!(
            parse_context_plan(json!({"protocol": 2, "startIndex": 0, "revision": "r"})).is_ok()
        );

        let prepared =
            prepare("s", &user_message(InputMessage::user_text("hi"))).expect("prepared");
        assert!(prepared
            .turn_body(
                "s",
                &parse_context_plan(json!({"protocol":2,"startIndex":9,"revision":"r"}))
                    .expect("plan")
            )
            .is_err());
    }

    #[test]
    fn response_maps_text_tool_and_usage() {
        let response = response_from_turn(
            json!({
                "threadId": "thread-1",
                "text": "Let me read that.",
                "tool": {
                    "callId": "exec-1",
                    "name": "read_file",
                    "arguments": {"path": "C:/a.txt"}
                },
                "usage": {
                    "inputTokens": 100,
                    "cachedInputTokens": 10,
                    "cacheWriteInputTokens": 5,
                    "outputTokens": 7,
                    "totalTokens": 107
                }
            }),
            "codex-app-server",
            "session-1",
        )
        .expect("response");

        assert_eq!(response.id, "thread-1");
        assert_eq!(response.stop_reason.as_deref(), Some("tool_use"));
        assert_eq!(response.usage.input_tokens, 85);
        assert_eq!(response.usage.cache_read_input_tokens, 10);
        assert_eq!(response.usage.cache_creation_input_tokens, 5);
        assert_eq!(response.usage.output_tokens, 7);
        assert_eq!(
            response.content,
            vec![
                OutputContentBlock::Text {
                    text: "Let me read that.".to_string(),
                },
                OutputContentBlock::ToolUse {
                    id: "exec-1".to_string(),
                    name: "read_file".to_string(),
                    input: json!({"path": "C:/a.txt"}),
                },
            ]
        );
    }

    #[test]
    fn response_defaults_missing_arguments_and_ends_turn() {
        let response = response_from_turn(json!({"text": "done"}), "codex-app-server", "session-1")
            .expect("response");

        assert_eq!(response.id, "session-1");
        assert_eq!(response.stop_reason.as_deref(), Some("end_turn"));
        assert_eq!(response.content.len(), 1);
    }

    #[test]
    fn invalid_responses_are_rejected() {
        for value in [
            json!({}),
            json!({"text":"ok", "threadId":""}),
            json!({"tool":{"callId":"", "name":"read"}}),
            json!({"tool":{"callId":"a", "name":"read", "arguments":[]}}),
        ] {
            assert!(response_from_turn(value, "model", "s").is_err());
        }
    }

    #[test]
    fn overflowing_usage_is_rejected_before_runtime_accounting() {
        for usage in [
            json!({"inputTokens":u64::MAX, "cachedInputTokens":u64::MAX,
                "cacheWriteInputTokens":u64::MAX, "outputTokens":u64::MAX}),
            json!({"inputTokens":u32::MAX, "outputTokens":1}),
            json!({"cachedInputTokens":u32::MAX, "cacheWriteInputTokens":1}),
        ] {
            let error = response_from_turn(json!({"text":"ok", "usage":usage}), "model", "s")
                .expect_err("usage cannot overflow downstream runtime counters");
            assert!(error.to_string().contains("usage exceeds"));
        }
    }

    #[test]
    fn response_surfaces_gateway_error_field() {
        let error = response_from_turn(
            json!({"error": "unknown session"}),
            "codex-app-server",
            "session-1",
        )
        .expect_err("error field must fail");

        assert!(error.to_string().contains("unknown session"));
    }
}
