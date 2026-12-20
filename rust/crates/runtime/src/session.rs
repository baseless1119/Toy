use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Display, Formatter};
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use crate::json::{JsonError, JsonValue};
use crate::usage::TokenUsage;

pub const CURRENT_SESSION_VERSION: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentBlock {
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: String,
    },
    ToolResult {
        tool_use_id: String,
        tool_name: String,
        output: String,
        is_error: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationMessage {
    pub role: MessageRole,
    pub blocks: Vec<ContentBlock>,
    pub usage: Option<TokenUsage>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionMeta {
    pub title: Option<String>,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
    pub parent_id: Option<String>,
    pub fork_index: Option<usize>,
    pub pinned: bool,
    pub tags: Vec<String>,
}

impl SessionMeta {
    #[must_use]
    pub fn to_json(&self) -> JsonValue {
        let mut object = BTreeMap::new();
        if let Some(title) = &self.title {
            object.insert("title".to_string(), JsonValue::String(title.clone()));
        }
        if let Some(created_at) = self.created_at {
            object.insert("created_at".to_string(), JsonValue::Number(created_at));
        }
        if let Some(updated_at) = self.updated_at {
            object.insert("updated_at".to_string(), JsonValue::Number(updated_at));
        }
        if let Some(parent_id) = &self.parent_id {
            object.insert(
                "parent_id".to_string(),
                JsonValue::String(parent_id.clone()),
            );
        }
        if let Some(fork_index) = self.fork_index {
            object.insert(
                "fork_index".to_string(),
                JsonValue::Number(i64::try_from(fork_index).unwrap_or(i64::MAX)),
            );
        }
        if self.pinned {
            object.insert("pinned".to_string(), JsonValue::Bool(true));
        }
        if !self.tags.is_empty() {
            object.insert(
                "tags".to_string(),
                JsonValue::Array(self.tags.iter().cloned().map(JsonValue::String).collect()),
            );
        }
        JsonValue::Object(object)
    }

    fn from_json(value: &JsonValue) -> Result<Self, SessionError> {
        let object = value
            .as_object()
            .ok_or_else(|| SessionError::Format("meta must be an object".to_string()))?;
        let tags = object
            .get("tags")
            .and_then(JsonValue::as_array)
            .map_or_default(|items| {
                items
                    .iter()
                    .filter_map(JsonValue::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            });
        Ok(Self {
            title: object
                .get("title")
                .and_then(JsonValue::as_str)
                .map(ToOwned::to_owned),
            created_at: object.get("created_at").and_then(JsonValue::as_i64),
            updated_at: object.get("updated_at").and_then(JsonValue::as_i64),
            parent_id: object
                .get("parent_id")
                .and_then(JsonValue::as_str)
                .map(ToOwned::to_owned),
            fork_index: object
                .get("fork_index")
                .and_then(JsonValue::as_i64)
                .and_then(|value| usize::try_from(value).ok()),
            pinned: object
                .get("pinned")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false),
            tags,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionStats {
    pub active_messages: usize,
    pub archived_messages: usize,
    pub user_messages: usize,
    pub assistant_messages: usize,
    pub tool_calls: usize,
    pub tool_errors: usize,
    pub usage: TokenUsage,
}

impl SessionStats {
    #[must_use]
    pub fn format_status_report(&self, model: Option<&str>) -> String {
        let pricing = model.and_then(crate::usage::pricing_for_model);
        let cost = pricing.map_or_else(
            || self.usage.estimate_cost_usd(),
            |tier| self.usage.estimate_cost_usd_with_pricing(tier),
        );
        let pricing_note = if model.is_some() && pricing.is_none() {
            " (pricing=estimated-default)"
        } else {
            ""
        };
        format!(
            "Messages: {} active, {} archived (user={}, assistant={})\n\
             Tools: {} calls, {} errors\n\
             Tokens: {} total (input={}, cache_write={}, cache_read={}, output={})\n\
             Cache hit: {:.1}% | Est. cost: {}{pricing_note}",
            self.active_messages,
            self.archived_messages,
            self.user_messages,
            self.assistant_messages,
            self.tool_calls,
            self.tool_errors,
            self.usage.total_tokens(),
            self.usage.input_tokens,
            self.usage.cache_creation_input_tokens,
            self.usage.cache_read_input_tokens,
            self.usage.output_tokens,
            self.usage.cache_hit_ratio() * 100.0,
            crate::usage::format_usd(cost.total_cost_usd()),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub version: u32,
    pub meta: SessionMeta,
    pub messages: Vec<ConversationMessage>,
    /// 已被压缩掉的早期消息。不参与模型上下文，但保留在会话文件里，
    /// 供 GUI 查看历史或在旧消息处开分支。
    pub archived: Vec<ConversationMessage>,
}

#[derive(Debug)]
pub enum SessionError {
    Io(std::io::Error),
    Json(JsonError),
    Format(String),
}

impl Display for SessionError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::Json(error) => write!(f, "{error}"),
            Self::Format(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<std::io::Error> for SessionError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<JsonError> for SessionError {
    fn from(value: JsonError) -> Self {
        Self::Json(value)
    }
}

impl Session {
    #[must_use]
    pub fn new() -> Self {
        Self {
            version: CURRENT_SESSION_VERSION,
            meta: SessionMeta::default(),
            messages: Vec::new(),
            archived: Vec::new(),
        }
    }

    pub fn save_to_path(&self, path: impl AsRef<Path>) -> Result<(), SessionError> {
        fs::write(path, self.to_json().render())?;
        Ok(())
    }

    pub fn load_from_path(path: impl AsRef<Path>) -> Result<Self, SessionError> {
        let path = path.as_ref();
        let contents = fs::read_to_string(path)?;
        let mut session = Self::from_json(&JsonValue::parse(&contents)?)?;
        let fallback = fs::metadata(path)
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
            .map(|duration| i64::try_from(duration.as_secs()).unwrap_or(i64::MAX));
        session.hydrate_missing_meta(fallback);
        Ok(session)
    }

    /// Fill in title and timestamps that older session files did not persist.
    pub fn hydrate_missing_meta(&mut self, fallback_time: Option<i64>) {
        if self.meta.title.is_none() {
            self.meta.title = derive_title(&self.messages);
        }
        if self.meta.created_at.is_none() {
            self.meta.created_at = fallback_time;
        }
        if self.meta.updated_at.is_none() {
            self.meta.updated_at = self.meta.created_at;
        }
    }

    #[must_use]
    pub fn title(&self) -> String {
        self.meta
            .title
            .clone()
            .or_else(|| derive_title(&self.messages))
            .unwrap_or_else(|| "Untitled session".to_string())
    }

    /// Aggregates message, tool, error, and billed usage statistics across
    /// both active and archived messages, inspired by Codex CLI `/status`.
    #[must_use]
    pub fn stats(&self) -> SessionStats {
        let mut stats = SessionStats {
            active_messages: self.messages.len(),
            archived_messages: self.archived.len(),
            ..SessionStats::default()
        };
        for message in self.archived.iter().chain(&self.messages) {
            match message.role {
                MessageRole::User => stats.user_messages += 1,
                MessageRole::Assistant => stats.assistant_messages += 1,
                MessageRole::System | MessageRole::Tool => {}
            }
            if let Some(usage) = message.usage {
                stats.usage = stats.usage.saturating_add(usage);
            }
            for block in &message.blocks {
                match block {
                    ContentBlock::ToolUse { .. } => stats.tool_calls += 1,
                    ContentBlock::ToolResult { is_error: true, .. } => stats.tool_errors += 1,
                    ContentBlock::Text { .. }
                    | ContentBlock::ToolResult {
                        is_error: false, ..
                    } => {}
                }
            }
        }
        stats
    }

    /// Largest prefix length `<= up_to` that does not cut a tool exchange in half.
    #[must_use]
    pub fn clean_prefix_len(&self, up_to: usize) -> usize {
        Self::clean_prefix_len_of(&self.messages, up_to)
    }

    /// 同上，但作用于任意消息切片（例如归档消息）。
    #[must_use]
    pub fn clean_prefix_len_of(messages: &[ConversationMessage], up_to: usize) -> usize {
        let mut keep = up_to.min(messages.len());
        while keep > 0 {
            let message = &messages[keep - 1];
            let has_tool_use = message
                .blocks
                .iter()
                .any(|block| matches!(block, ContentBlock::ToolUse { .. }));
            if message.role == MessageRole::Tool || has_tool_use {
                keep -= 1;
            } else {
                break;
            }
        }
        keep
    }

    pub fn truncate_to_clean_prefix(&mut self, up_to: usize) {
        let keep = self.clean_prefix_len(up_to);
        self.messages.truncate(keep);
    }

    /// Replace the text of an assistant or system (compressed memory) message
    /// with `new_text`, keeping any tool blocks so the exchange stays valid.
    pub fn edit_message_text(
        &mut self,
        index: usize,
        new_text: impl Into<String>,
    ) -> Result<(), SessionError> {
        let new_text = new_text.into();
        if new_text.trim().is_empty() {
            return Err(SessionError::Format(
                "edited message text must not be empty".to_string(),
            ));
        }
        let Some(message) = self.messages.get_mut(index) else {
            return Err(SessionError::Format(format!(
                "message index {index} out of range"
            )));
        };
        if !matches!(message.role, MessageRole::Assistant | MessageRole::System) {
            return Err(SessionError::Format(
                "only assistant and system messages can be edited".to_string(),
            ));
        }

        let mut blocks = Vec::with_capacity(message.blocks.len());
        let mut text_written = false;
        for block in std::mem::take(&mut message.blocks) {
            match block {
                ContentBlock::Text { .. } => {
                    if !text_written {
                        text_written = true;
                        blocks.push(ContentBlock::Text {
                            text: new_text.clone(),
                        });
                    }
                }
                other => blocks.push(other),
            }
        }
        if !text_written {
            blocks.insert(0, ContentBlock::Text { text: new_text });
        }
        message.blocks = blocks;
        Ok(())
    }

    /// Remove a single message and any tool blocks that would become unpaired.
    pub fn remove_message(&mut self, index: usize) -> Result<(), SessionError> {
        if index >= self.messages.len() {
            return Err(SessionError::Format(format!(
                "message index {index} out of range"
            )));
        }
        let removed = self.messages.remove(index);
        let mut removed_tool_use_ids = BTreeSet::new();
        let mut removed_tool_result_ids = BTreeSet::new();
        for block in &removed.blocks {
            match block {
                ContentBlock::ToolUse { id, .. } => {
                    removed_tool_use_ids.insert(id.clone());
                }
                ContentBlock::ToolResult { tool_use_id, .. } => {
                    removed_tool_result_ids.insert(tool_use_id.clone());
                }
                ContentBlock::Text { .. } => {}
            }
        }

        if !removed_tool_use_ids.is_empty() {
            self.messages.retain(|message| {
                !message.blocks.iter().any(|block| {
                    matches!(block, ContentBlock::ToolResult { tool_use_id, .. }
                        if removed_tool_use_ids.contains(tool_use_id))
                })
            });
        }
        if !removed_tool_result_ids.is_empty() {
            for message in &mut self.messages {
                message.blocks.retain(|block| {
                    !matches!(block, ContentBlock::ToolUse { id, .. }
                        if removed_tool_result_ids.contains(id))
                });
            }
            self.messages.retain(|message| !message.blocks.is_empty());
        }

        self.repair_tool_pairing();
        Ok(())
    }

    fn repair_tool_pairing(&mut self) {
        let tool_use_ids = self.collect_tool_ids(|block| match block {
            ContentBlock::ToolUse { id, .. } => Some(id.clone()),
            _ => None,
        });
        let tool_result_ids = self.collect_tool_ids(|block| match block {
            ContentBlock::ToolResult { tool_use_id, .. } => Some(tool_use_id.clone()),
            _ => None,
        });

        for message in &mut self.messages {
            message.blocks.retain(|block| match block {
                ContentBlock::ToolUse { id, .. } => tool_result_ids.contains(id),
                ContentBlock::ToolResult { tool_use_id, .. } => tool_use_ids.contains(tool_use_id),
                ContentBlock::Text { .. } => true,
            });
        }
        self.messages.retain(|message| !message.blocks.is_empty());
    }

    fn collect_tool_ids(
        &self,
        extract: impl Fn(&ContentBlock) -> Option<String>,
    ) -> BTreeSet<String> {
        self.messages
            .iter()
            .flat_map(|message| message.blocks.iter())
            .filter_map(extract)
            .collect()
    }

    #[must_use]
    pub fn to_json(&self) -> JsonValue {
        let mut object = BTreeMap::new();
        object.insert(
            "version".to_string(),
            JsonValue::Number(i64::from(CURRENT_SESSION_VERSION)),
        );
        object.insert("meta".to_string(), self.meta.to_json());
        object.insert(
            "messages".to_string(),
            JsonValue::Array(
                self.messages
                    .iter()
                    .map(ConversationMessage::to_json)
                    .collect(),
            ),
        );
        if !self.archived.is_empty() {
            object.insert(
                "archived".to_string(),
                JsonValue::Array(
                    self.archived
                        .iter()
                        .map(ConversationMessage::to_json)
                        .collect(),
                ),
            );
        }
        JsonValue::Object(object)
    }

    pub fn from_json(value: &JsonValue) -> Result<Self, SessionError> {
        let object = value
            .as_object()
            .ok_or_else(|| SessionError::Format("session must be an object".to_string()))?;
        let version = object
            .get("version")
            .and_then(JsonValue::as_i64)
            .ok_or_else(|| SessionError::Format("missing version".to_string()))?;
        let version = u32::try_from(version)
            .map_err(|_| SessionError::Format("version out of range".to_string()))?;
        let meta = object
            .get("meta")
            .map(SessionMeta::from_json)
            .transpose()?
            .unwrap_or_default();
        let messages = object
            .get("messages")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| SessionError::Format("missing messages".to_string()))?
            .iter()
            .map(ConversationMessage::from_json)
            .collect::<Result<Vec<_>, _>>()?;
        let archived = object
            .get("archived")
            .and_then(JsonValue::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(ConversationMessage::from_json)
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            version,
            meta,
            messages,
            archived,
        })
    }
}

fn derive_title(messages: &[ConversationMessage]) -> Option<String> {
    let text = messages
        .iter()
        .find(|message| message.role == MessageRole::User)?
        .blocks
        .iter()
        .find_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })?;
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let mut title = collapsed.chars().take(80).collect::<String>();
    if collapsed.chars().count() > 80 {
        title.push('…');
    }
    Some(title)
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl ConversationMessage {
    #[must_use]
    pub fn user_text(text: impl Into<String>) -> Self {
        Self {
            role: MessageRole::User,
            blocks: vec![ContentBlock::Text { text: text.into() }],
            usage: None,
        }
    }

    #[must_use]
    pub fn assistant(blocks: Vec<ContentBlock>) -> Self {
        Self {
            role: MessageRole::Assistant,
            blocks,
            usage: None,
        }
    }

    #[must_use]
    pub fn assistant_with_usage(blocks: Vec<ContentBlock>, usage: Option<TokenUsage>) -> Self {
        Self {
            role: MessageRole::Assistant,
            blocks,
            usage,
        }
    }

    #[must_use]
    pub fn tool_result(
        tool_use_id: impl Into<String>,
        tool_name: impl Into<String>,
        output: impl Into<String>,
        is_error: bool,
    ) -> Self {
        Self {
            role: MessageRole::Tool,
            blocks: vec![ContentBlock::ToolResult {
                tool_use_id: tool_use_id.into(),
                tool_name: tool_name.into(),
                output: output.into(),
                is_error,
            }],
            usage: None,
        }
    }

    #[must_use]
    pub fn to_json(&self) -> JsonValue {
        let mut object = BTreeMap::new();
        object.insert(
            "role".to_string(),
            JsonValue::String(
                match self.role {
                    MessageRole::System => "system",
                    MessageRole::User => "user",
                    MessageRole::Assistant => "assistant",
                    MessageRole::Tool => "tool",
                }
                .to_string(),
            ),
        );
        object.insert(
            "blocks".to_string(),
            JsonValue::Array(self.blocks.iter().map(ContentBlock::to_json).collect()),
        );
        if let Some(usage) = self.usage {
            object.insert("usage".to_string(), usage_to_json(usage));
        }
        JsonValue::Object(object)
    }

    pub(crate) fn from_json(value: &JsonValue) -> Result<Self, SessionError> {
        let object = value
            .as_object()
            .ok_or_else(|| SessionError::Format("message must be an object".to_string()))?;
        let role = match object
            .get("role")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| SessionError::Format("missing role".to_string()))?
        {
            "system" => MessageRole::System,
            "user" => MessageRole::User,
            "assistant" => MessageRole::Assistant,
            "tool" => MessageRole::Tool,
            other => {
                return Err(SessionError::Format(format!(
                    "unsupported message role: {other}"
                )))
            }
        };
        let blocks = object
            .get("blocks")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| SessionError::Format("missing blocks".to_string()))?
            .iter()
            .map(ContentBlock::from_json)
            .collect::<Result<Vec<_>, _>>()?;
        let usage = object.get("usage").map(usage_from_json).transpose()?;
        Ok(Self {
            role,
            blocks,
            usage,
        })
    }
}

impl ContentBlock {
    #[must_use]
    pub fn to_json(&self) -> JsonValue {
        let mut object = BTreeMap::new();
        match self {
            Self::Text { text } => {
                object.insert("type".to_string(), JsonValue::String("text".to_string()));
                object.insert("text".to_string(), JsonValue::String(text.clone()));
            }
            Self::ToolUse { id, name, input } => {
                object.insert(
                    "type".to_string(),
                    JsonValue::String("tool_use".to_string()),
                );
                object.insert("id".to_string(), JsonValue::String(id.clone()));
                object.insert("name".to_string(), JsonValue::String(name.clone()));
                object.insert("input".to_string(), JsonValue::String(input.clone()));
            }
            Self::ToolResult {
                tool_use_id,
                tool_name,
                output,
                is_error,
            } => {
                object.insert(
                    "type".to_string(),
                    JsonValue::String("tool_result".to_string()),
                );
                object.insert(
                    "tool_use_id".to_string(),
                    JsonValue::String(tool_use_id.clone()),
                );
                object.insert(
                    "tool_name".to_string(),
                    JsonValue::String(tool_name.clone()),
                );
                object.insert("output".to_string(), JsonValue::String(output.clone()));
                object.insert("is_error".to_string(), JsonValue::Bool(*is_error));
            }
        }
        JsonValue::Object(object)
    }

    fn from_json(value: &JsonValue) -> Result<Self, SessionError> {
        let object = value
            .as_object()
            .ok_or_else(|| SessionError::Format("block must be an object".to_string()))?;
        match object
            .get("type")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| SessionError::Format("missing block type".to_string()))?
        {
            "text" => Ok(Self::Text {
                text: required_string(object, "text")?,
            }),
            "tool_use" => Ok(Self::ToolUse {
                id: required_string(object, "id")?,
                name: required_string(object, "name")?,
                input: required_string(object, "input")?,
            }),
            "tool_result" => Ok(Self::ToolResult {
                tool_use_id: required_string(object, "tool_use_id")?,
                tool_name: required_string(object, "tool_name")?,
                output: required_string(object, "output")?,
                is_error: object
                    .get("is_error")
                    .and_then(JsonValue::as_bool)
                    .ok_or_else(|| SessionError::Format("missing is_error".to_string()))?,
            }),
            other => Err(SessionError::Format(format!(
                "unsupported block type: {other}"
            ))),
        }
    }
}

fn usage_to_json(usage: TokenUsage) -> JsonValue {
    let mut object = BTreeMap::new();
    object.insert(
        "input_tokens".to_string(),
        JsonValue::Number(i64::from(usage.input_tokens)),
    );
    object.insert(
        "output_tokens".to_string(),
        JsonValue::Number(i64::from(usage.output_tokens)),
    );
    object.insert(
        "cache_creation_input_tokens".to_string(),
        JsonValue::Number(i64::from(usage.cache_creation_input_tokens)),
    );
    object.insert(
        "cache_read_input_tokens".to_string(),
        JsonValue::Number(i64::from(usage.cache_read_input_tokens)),
    );
    JsonValue::Object(object)
}

fn usage_from_json(value: &JsonValue) -> Result<TokenUsage, SessionError> {
    let object = value
        .as_object()
        .ok_or_else(|| SessionError::Format("usage must be an object".to_string()))?;
    Ok(TokenUsage {
        input_tokens: required_u32(object, "input_tokens")?,
        output_tokens: required_u32(object, "output_tokens")?,
        cache_creation_input_tokens: required_u32(object, "cache_creation_input_tokens")?,
        cache_read_input_tokens: required_u32(object, "cache_read_input_tokens")?,
    })
}

fn required_string(
    object: &BTreeMap<String, JsonValue>,
    key: &str,
) -> Result<String, SessionError> {
    object
        .get(key)
        .and_then(JsonValue::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| SessionError::Format(format!("missing {key}")))
}

fn required_u32(object: &BTreeMap<String, JsonValue>, key: &str) -> Result<u32, SessionError> {
    let value = object
        .get(key)
        .and_then(JsonValue::as_i64)
        .ok_or_else(|| SessionError::Format(format!("missing {key}")))?;
    u32::try_from(value).map_err(|_| SessionError::Format(format!("{key} out of range")))
}

#[cfg(test)]
mod tests {
    use super::{ContentBlock, ConversationMessage, MessageRole, Session};
    use crate::usage::TokenUsage;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn persists_and_restores_session_json() {
        let mut session = Session::new();
        session
            .messages
            .push(ConversationMessage::user_text("hello"));
        session
            .messages
            .push(ConversationMessage::assistant_with_usage(
                vec![
                    ContentBlock::Text {
                        text: "thinking".to_string(),
                    },
                    ContentBlock::ToolUse {
                        id: "tool-1".to_string(),
                        name: "bash".to_string(),
                        input: "echo hi".to_string(),
                    },
                ],
                Some(TokenUsage {
                    input_tokens: 10,
                    output_tokens: 4,
                    cache_creation_input_tokens: 1,
                    cache_read_input_tokens: 2,
                }),
            ));
        session.messages.push(ConversationMessage::tool_result(
            "tool-1", "bash", "hi", false,
        ));
        session
            .archived
            .push(ConversationMessage::user_text("very old message"));

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time should be after epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!("runtime-session-{nanos}.json"));
        session.save_to_path(&path).expect("session should save");
        let restored = Session::load_from_path(&path).expect("session should load");
        fs::remove_file(&path).expect("temp file should be removable");

        assert_eq!(restored.messages, session.messages);
        assert_eq!(restored.archived, session.archived);
        assert_eq!(restored.title(), "hello");
        assert_eq!(restored.messages[2].role, MessageRole::Tool);
        assert_eq!(
            restored.messages[1].usage.expect("usage").total_tokens(),
            17
        );
    }

    #[test]
    fn edits_assistant_text_while_keeping_tool_blocks() {
        let mut session = Session::new();
        session
            .messages
            .push(ConversationMessage::user_text("hello"));
        session.messages.push(ConversationMessage::assistant(vec![
            ContentBlock::Text {
                text: "before".to_string(),
            },
            ContentBlock::ToolUse {
                id: "tool-1".to_string(),
                name: "bash".to_string(),
                input: "echo hi".to_string(),
            },
            ContentBlock::Text {
                text: "after".to_string(),
            },
        ]));

        session
            .edit_message_text(1, "edited answer")
            .expect("assistant message should be editable");

        assert_eq!(session.messages[1].blocks.len(), 2);
        assert_eq!(
            session.messages[1].blocks[0],
            ContentBlock::Text {
                text: "edited answer".to_string()
            }
        );
        assert!(matches!(
            session.messages[1].blocks[1],
            ContentBlock::ToolUse { .. }
        ));
    }

    #[test]
    fn rejects_editing_non_assistant_or_empty_messages() {
        let mut session = Session::new();
        session
            .messages
            .push(ConversationMessage::user_text("hello"));
        session
            .messages
            .push(ConversationMessage::assistant(vec![ContentBlock::Text {
                text: "answer".to_string(),
            }]));

        assert!(session.edit_message_text(0, "rewritten").is_err());
        assert!(session.edit_message_text(1, "   ").is_err());
        assert!(session.edit_message_text(9, "rewritten").is_err());
        assert_eq!(session.messages[1].blocks.len(), 1);
    }

    #[test]
    fn edits_system_memory_text() {
        let mut session = Session::new();
        session.messages.push(ConversationMessage {
            role: MessageRole::System,
            blocks: vec![ContentBlock::Text {
                text: "old memory".to_string(),
            }],
            usage: None,
        });

        session.edit_message_text(0, "new memory").unwrap();

        assert_eq!(
            session.messages[0].blocks[0],
            ContentBlock::Text {
                text: "new memory".to_string()
            }
        );
    }

    #[test]
    fn pinned_and_tags_omit_defaults_and_round_trip() {
        let plain = Session::new();
        let plain_json = plain.to_json().render();
        assert!(!plain_json.contains("\"pinned\""));
        assert!(!plain_json.contains("\"tags\""));

        let mut tagged = Session::new();
        tagged.meta.pinned = true;
        tagged.meta.tags = vec!["rust".to_string(), "urgent".to_string()];
        let rendered = tagged.to_json().render();
        let parsed = crate::json::JsonValue::parse(&rendered).expect("parse");
        let restored = Session::from_json(&parsed).expect("restore");
        assert!(restored.meta.pinned);
        assert_eq!(restored.meta.tags, vec!["rust", "urgent"]);
    }

    #[test]
    fn computes_session_stats_and_formats_status_report() {
        let mut session = Session::new();
        session
            .archived
            .push(ConversationMessage::assistant_with_usage(
                vec![ContentBlock::Text {
                    text: "old".to_string(),
                }],
                Some(TokenUsage {
                    input_tokens: 100,
                    output_tokens: 20,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 300,
                }),
            ));
        session.messages.push(ConversationMessage::user_text("hi"));
        session.messages.push(ConversationMessage::assistant(vec![
            ContentBlock::ToolUse {
                id: "t1".to_string(),
                name: "bash".to_string(),
                input: "{}".to_string(),
            },
        ]));
        session
            .messages
            .push(ConversationMessage::tool_result("t1", "bash", "fail", true));

        let stats = session.stats();
        assert_eq!(stats.active_messages, 3);
        assert_eq!(stats.archived_messages, 1);
        assert_eq!(stats.user_messages, 1);
        assert_eq!(stats.assistant_messages, 2);
        assert_eq!(stats.tool_calls, 1);
        assert_eq!(stats.tool_errors, 1);
        assert_eq!(stats.usage.total_tokens(), 420);

        let report = stats.format_status_report(Some("claude-haiku-4-5"));
        assert!(report.contains("Messages: 3 active, 1 archived"));
        assert!(report.contains("Tools: 1 calls, 1 errors"));
        assert!(report.contains("Cache hit: 75.0%"));
    }
}
