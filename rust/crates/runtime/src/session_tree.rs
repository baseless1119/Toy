use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::json::JsonValue;
use crate::{ContentBlock, ConversationMessage, MessageRole, Session, SessionError};

/// Durable kinds of records that may appear in a session tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionEntryKind {
    User,
    Assistant,
    ToolResult,
    Compaction,
    ContextRevision,
    ModelChange,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionEntry {
    pub entry_id: String,
    pub parent_id: Option<String>,
    pub kind: SessionEntryKind,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionContextMessage {
    pub role: String,
    pub content: String,
    pub entry_id: String,
}

/// A leaf (or the currently selected internal node) available for navigation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionBranchMetadata {
    pub entry_id: String,
    pub parent_id: Option<String>,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CompactionProjection {
    removed_message_count: usize,
    summary_message: String,
    archive_record: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ContextRevision {
    start: usize,
    removed_message_count: usize,
    inserted_messages: Vec<String>,
}

/// Durable history plus a selected model-context projection. Message payloads
/// use the existing canonical message JSON, not flattened display text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTree {
    #[serde(default, skip_serializing_if = "is_legacy_version")]
    format_version: u32,
    entries: BTreeMap<String, SessionEntry>,
    active_entry_id: Option<String>,
    next_id: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) display_thinking: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) reply_times: BTreeMap<String, i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    baseline: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    message_payloads: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    compactions: BTreeMap<String, CompactionProjection>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    context_revisions: BTreeMap<String, ContextRevision>,
}

impl SessionTree {
    /// Migrates the active linear message list of a legacy session into a
    /// root-to-leaf tree without changing the original session.
    #[must_use]
    pub fn from_linear_session(session: &Session) -> Self {
        let mut baseline = session.clone();
        baseline.messages.clear();
        let mut tree = Self {
            format_version: 1,
            baseline: Some(render_baseline(&baseline)),
            ..Self::default()
        };
        for message in &session.messages {
            tree.append_message(message);
        }
        tree
    }

    pub fn append_system_event(&mut self, content: impl Into<String>) -> String {
        self.append_message(&ConversationMessage {
            role: MessageRole::System,
            blocks: vec![ContentBlock::Text {
                text: content.into(),
            }],
            usage: None,
        })
    }

    pub fn record_compaction(&mut self, summary: impl Into<String>) -> String {
        self.append(SessionEntryKind::Compaction, summary)
    }

    pub fn record_model_change(&mut self, model: impl Into<String>) -> String {
        self.append(SessionEntryKind::ModelChange, model)
    }

    pub fn append(&mut self, kind: SessionEntryKind, content: impl Into<String>) -> String {
        let entry_id = self.allocate_id();
        let entry = SessionEntry {
            entry_id: entry_id.clone(),
            parent_id: self.active_entry_id.clone(),
            kind,
            content: content.into(),
        };
        self.entries.insert(entry_id.clone(), entry);
        self.active_entry_id = Some(entry_id.clone());
        entry_id
    }

    pub fn fork(&mut self, entry_id: &str) -> Option<String> {
        if self.entries.contains_key(entry_id) {
            self.active_entry_id = Some(entry_id.to_string());
            Some(entry_id.to_string())
        } else {
            None
        }
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        self.validate().map_err(serde::ser::Error::custom)?;
        serde_json::to_string_pretty(self)
    }

    /// Serialize an already-validated tree without repeating full-tree JSON
    /// payload validation. Callers must have validated the tree via
    /// `restore_session` immediately prior to serialization.
    pub(crate) fn to_json_validated(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn from_json(value: &str) -> Result<Self, serde_json::Error> {
        let tree: Self = serde_json::from_str(value)?;
        tree.validate().map_err(serde::de::Error::custom)?;
        Ok(tree)
    }

    /// Appends a lossless message while retaining the original display API.
    pub fn append_message(&mut self, message: &ConversationMessage) -> String {
        self.format_version = self.format_version.max(1);
        let id = self.append(message_kind(message), render_message(message));
        self.message_payloads
            .insert(id.clone(), message.to_json().render());
        id
    }

    /// Reconstructs the active context and archive. Runtime-only markers never
    /// become provider instructions; a typed compaction applies its delta.
    pub fn restore_session(&self) -> Result<Session, SessionError> {
        self.validate()?;
        let mut session = self.baseline_session()?;
        for entry in self.active_branch() {
            if let Some(delta) = self.context_revisions.get(&entry.entry_id) {
                let end = delta
                    .start
                    .checked_add(delta.removed_message_count)
                    .filter(|end| *end <= session.messages.len())
                    .ok_or_else(|| format_error("context revision is out of bounds"))?;
                let inserted = delta
                    .inserted_messages
                    .iter()
                    .map(|payload| parse_message(payload))
                    .collect::<Result<Vec<_>, _>>()?;
                session.messages.splice(delta.start..end, inserted);
            } else if let Some(delta) = self.compactions.get(&entry.entry_id) {
                if delta.removed_message_count > session.messages.len() {
                    return Err(format_error(
                        "compaction removes more messages than its branch contains",
                    ));
                }
                session
                    .archived
                    .extend(session.messages.drain(..delta.removed_message_count));
                session.archived.push(parse_message(&delta.archive_record)?);
                session
                    .messages
                    .insert(0, parse_message(&delta.summary_message)?);
            } else if let Some(payload) = self.message_payloads.get(&entry.entry_id) {
                session.messages.push(parse_message(payload)?);
            } else {
                let role = match entry.kind {
                    SessionEntryKind::User => MessageRole::User,
                    SessionEntryKind::Assistant => MessageRole::Assistant,
                    SessionEntryKind::System => MessageRole::System,
                    SessionEntryKind::ToolResult => return Err(format_error(
                        "legacy tree tool entry has no lossless payload; migrate with its matching linear session",
                    )),
                    SessionEntryKind::ContextRevision => return Err(format_error("context revision has no typed delta")),
                    SessionEntryKind::Compaction | SessionEntryKind::ModelChange => continue,
                };
                // Legacy display-only assistant entries may also contain tool
                // calls. Only plain text is safe without a companion session.
                if role == MessageRole::Assistant && entry.content.contains("tool_use ") {
                    return Err(format_error(
                        "legacy assistant tool entry has no lossless payload",
                    ));
                }
                if self.baseline.is_some() {
                    return Err(format_error("message entry has no lossless payload; legacy inactive branches require explicit reconciliation"));
                }
                session.messages.push(ConversationMessage {
                    role,
                    blocks: vec![ContentBlock::Text {
                        text: entry.content.clone(),
                    }],
                    usage: None,
                });
            }
        }
        Ok(session)
    }

    /// Upgrades an old display tree only when its active messages match the
    /// companion linear session. Divergent histories are not silently merged.
    pub(crate) fn hydrate_legacy(&mut self, session: &Session) -> Result<(), SessionError> {
        if self.baseline.is_some() {
            return Ok(());
        }
        let entries = self
            .active_branch()
            .into_iter()
            .filter(|entry| {
                !matches!(
                    entry.kind,
                    SessionEntryKind::ModelChange | SessionEntryKind::Compaction
                )
            })
            .collect::<Vec<_>>();
        if entries.len() != session.messages.len()
            || entries
                .iter()
                .zip(&session.messages)
                .any(|(entry, message)| {
                    entry.kind != message_kind(message) || entry.content != render_message(message)
                })
        {
            return Err(format_error(
                "legacy tree and linear session differ; explicit reconciliation is required",
            ));
        }
        let payloads = entries
            .iter()
            .zip(&session.messages)
            .map(|(entry, message)| (entry.entry_id.clone(), message.to_json().render()))
            .collect::<Vec<_>>();
        self.message_payloads.extend(payloads);
        self.format_version = 1;
        let mut baseline = session.clone();
        baseline.messages.clear();
        self.baseline = Some(render_baseline(&baseline));
        Ok(())
    }

    pub(crate) fn has_baseline(&self) -> bool {
        self.baseline.is_some()
    }

    /// Changes host-owned metadata without rebuilding or discarding history.
    pub fn update_metadata(&mut self, meta: crate::SessionMeta) -> Result<Session, SessionError> {
        let mut session = self.restore_session()?;
        session.meta = meta;
        self.set_meta(&session)?;
        Ok(session)
    }

    /// Applies the same validated context edit used by `ConversationRuntime`.
    pub fn replace_active_messages(
        &mut self,
        messages: Vec<ConversationMessage>,
    ) -> Result<Session, SessionError> {
        let mut session = self.restore_session()?;
        let before = std::mem::replace(&mut session.messages, messages);
        crate::conversation::validate_branch_context(&session)?;
        self.append_context_revision(&before, &session.messages);
        Ok(session)
    }

    /// Host-side compaction uses the shared projection, never a new linear tree.
    pub fn apply_compaction(
        &mut self,
        config: crate::CompactionConfig,
    ) -> Result<crate::CompactionResult, SessionError> {
        let session = self.restore_session()?;
        crate::conversation::validate_branch_context(&session)?;
        let result = crate::compact_session(&session, config);
        crate::conversation::validate_branch_context(&result.compacted_session)?;
        if result.removed_message_count > 0 {
            self.append_compaction(&result.compacted_session, result.removed_message_count);
        }
        Ok(result)
    }

    pub(crate) fn set_meta(&mut self, session: &Session) -> Result<(), SessionError> {
        let mut baseline = self.baseline_session()?;
        baseline.meta = session.meta.clone();
        self.baseline = Some(render_baseline(&baseline));
        Ok(())
    }

    pub(crate) fn append_compaction(&mut self, session: &Session, removed: usize) {
        let summary = &session.messages[0];
        let record = &session.archived[session.archived.len() - 1];
        let id = self.record_compaction(render_message(summary));
        self.compactions.insert(
            id,
            CompactionProjection {
                removed_message_count: removed,
                summary_message: summary.to_json().render(),
                archive_record: record.to_json().render(),
            },
        );
    }

    pub(crate) fn append_context_revision(
        &mut self,
        before: &[ConversationMessage],
        after: &[ConversationMessage],
    ) -> Option<String> {
        let start = before.iter().zip(after).take_while(|(a, b)| a == b).count();
        if start == before.len() && start == after.len() {
            return None;
        }
        let suffix = before[start..]
            .iter()
            .rev()
            .zip(after[start..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let removed_message_count = before.len() - start - suffix;
        let inserted_messages = after[start..after.len() - suffix]
            .iter()
            .map(|message| message.to_json().render())
            .collect::<Vec<_>>();
        let id = self.append(
            SessionEntryKind::ContextRevision,
            format!(
                "Replace {removed_message_count} messages at {start} with {} messages",
                inserted_messages.len(),
            ),
        );
        self.context_revisions.insert(
            id.clone(),
            ContextRevision {
                start,
                removed_message_count,
                inserted_messages,
            },
        );
        self.format_version = 2;
        Some(id)
    }

    /// Deterministic leaf metadata, including an internal node selected by fork.
    #[must_use]
    pub fn branches(&self) -> Vec<SessionBranchMetadata> {
        let parents = self
            .entries
            .values()
            .filter_map(|entry| entry.parent_id.as_deref())
            .collect::<BTreeSet<_>>();
        self.entries
            .values()
            .filter(|entry| {
                !parents.contains(entry.entry_id.as_str())
                    || self.active_entry_id() == Some(entry.entry_id.as_str())
            })
            .map(|entry| SessionBranchMetadata {
                entry_id: entry.entry_id.clone(),
                parent_id: entry.parent_id.clone(),
                is_active: self.active_entry_id() == Some(entry.entry_id.as_str()),
            })
            .collect()
    }

    /// Informational only: the host must explicitly select/configure a provider.
    #[must_use]
    pub fn active_model(&self) -> Option<&str> {
        self.active_branch()
            .into_iter()
            .rev()
            .find(|entry| entry.kind == SessionEntryKind::ModelChange)
            .map(|entry| entry.content.as_str())
    }

    fn baseline_session(&self) -> Result<Session, SessionError> {
        self.baseline.as_deref().map_or_else(
            || Ok(Session::new()),
            |value| Session::from_json(&JsonValue::parse(value)?),
        )
    }

    fn validate(&self) -> Result<(), SessionError> {
        if self.format_version > 2 {
            return Err(format_error("unsupported session tree format version"));
        }
        if self
            .active_entry_id
            .as_ref()
            .is_some_and(|id| !self.entries.contains_key(id))
        {
            return Err(format_error("active entry does not exist"));
        }
        let baseline = self.baseline_session()?;
        if !baseline.messages.is_empty() {
            return Err(format_error(
                "tree baseline must not contain active messages",
            ));
        }
        let mut finished = BTreeSet::new();
        for (key, entry) in &self.entries {
            if entry.kind == SessionEntryKind::ContextRevision
                && !self.context_revisions.contains_key(key)
            {
                return Err(format_error("context revision has no typed delta"));
            }
            if key.is_empty() || key != &entry.entry_id {
                return Err(format_error("tree entry key/id mismatch"));
            }
            let mut path = BTreeSet::new();
            let mut current = Some(key.as_str());
            while let Some(id) = current {
                if finished.contains(id) {
                    break;
                }
                if !path.insert(id) {
                    return Err(format_error("cycle in session tree"));
                }
                let parent = self
                    .entries
                    .get(id)
                    .ok_or_else(|| format_error("missing tree parent"))?;
                current = parent.parent_id.as_deref();
            }
            finished.extend(path);
        }
        for (id, payload) in &self.message_payloads {
            let message = parse_message(payload)?;
            if self
                .entries
                .get(id)
                .is_none_or(|entry| entry.kind != message_kind(&message))
            {
                return Err(format_error("message payload kind/id mismatch"));
            }
        }
        for (id, delta) in &self.context_revisions {
            if self.format_version < 2
                || self
                    .entries
                    .get(id)
                    .is_none_or(|entry| entry.kind != SessionEntryKind::ContextRevision)
                || (delta.removed_message_count == 0 && delta.inserted_messages.is_empty())
                || delta
                    .start
                    .checked_add(delta.removed_message_count)
                    .is_none()
            {
                return Err(format_error("invalid context revision"));
            }
            for payload in &delta.inserted_messages {
                parse_message(payload)?;
            }
        }
        for (id, delta) in &self.compactions {
            if self
                .entries
                .get(id)
                .is_none_or(|entry| entry.kind != SessionEntryKind::Compaction)
                || delta.removed_message_count == 0
                || parse_message(&delta.summary_message)?.role != MessageRole::System
            {
                return Err(format_error("invalid compaction projection"));
            }
            parse_message(&delta.archive_record)?;
        }
        Ok(())
    }

    #[must_use]
    pub fn active_display_entries(&self) -> Vec<Option<&str>> {
        let mut notes = Vec::new();
        for entry in self.active_branch() {
            if let Some(delta) = self.context_revisions.get(&entry.entry_id) {
                notes.splice(
                    delta.start..delta.start + delta.removed_message_count,
                    std::iter::repeat_n(None, delta.inserted_messages.len()),
                );
            } else if let Some(delta) = self.compactions.get(&entry.entry_id) {
                notes.splice(..delta.removed_message_count, [None]);
            } else if self.message_payloads.contains_key(&entry.entry_id)
                || matches!(
                    entry.kind,
                    SessionEntryKind::User | SessionEntryKind::Assistant | SessionEntryKind::System
                )
            {
                notes.push(Some(entry.entry_id.as_str()));
            }
        }
        notes
    }

    #[must_use]
    pub fn display_note(&self, id: &str) -> Option<&str> {
        self.display_thinking.get(id).map(String::as_str)
    }
    #[must_use]
    pub fn reply_time(&self, id: &str) -> Option<i64> {
        self.reply_times.get(id).copied()
    }

    #[must_use]
    pub fn active_entry_id(&self) -> Option<&str> {
        self.active_entry_id.as_deref()
    }

    #[must_use]
    pub fn get(&self, entry_id: &str) -> Option<&SessionEntry> {
        self.entries.get(entry_id)
    }

    /// Legacy display projection, not lossless provider context. It includes
    /// historical messages superseded by compaction; use `restore_session`
    /// for the actual model context and structured tool blocks.
    #[must_use]
    pub fn project_active_branch(&self) -> Vec<SessionContextMessage> {
        self.active_branch()
            .into_iter()
            .filter_map(|entry| {
                let role = match entry.kind {
                    SessionEntryKind::User => "user",
                    SessionEntryKind::Assistant => "assistant",
                    SessionEntryKind::ToolResult => "tool",
                    SessionEntryKind::System => "system",
                    SessionEntryKind::Compaction
                    | SessionEntryKind::ContextRevision
                    | SessionEntryKind::ModelChange => return None,
                };
                Some(SessionContextMessage {
                    role: role.to_string(),
                    content: entry.content.clone(),
                    entry_id: entry.entry_id.clone(),
                })
            })
            .collect()
    }

    #[must_use]
    pub fn active_branch(&self) -> Vec<&SessionEntry> {
        let mut branch = Vec::new();
        let mut current = self.active_entry_id.as_deref();
        let mut seen = BTreeSet::new();
        while let Some(id) = current {
            // Also bound traversal for callers using serde Deserialize directly.
            if !seen.insert(id) {
                break;
            }
            let Some(entry) = self.entries.get(id) else {
                break;
            };
            branch.push(entry);
            current = entry.parent_id.as_deref();
        }
        branch.reverse();
        branch
    }

    fn allocate_id(&mut self) -> String {
        loop {
            self.next_id = self.next_id.wrapping_add(1);
            let id = format!("entry-{}", self.next_id);
            if !self.entries.contains_key(&id) {
                return id;
            }
        }
    }
}

// Serde's skip_serializing_if callback requires a reference.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_legacy_version(version: &u32) -> bool {
    *version == 0
}

fn render_baseline(session: &Session) -> String {
    let mut value = session.to_json();
    // Linear exports deliberately upgrade their wire version. A tree baseline
    // must also preserve the in-memory session version for exact projections.
    if let JsonValue::Object(fields) = &mut value {
        fields.insert(
            "version".to_string(),
            JsonValue::Number(i64::from(session.version)),
        );
    }
    value.render()
}

fn format_error(message: &str) -> SessionError {
    SessionError::Format(message.to_string())
}

fn parse_message(value: &str) -> Result<ConversationMessage, SessionError> {
    ConversationMessage::from_json(&JsonValue::parse(value)?)
}

fn message_kind(message: &ConversationMessage) -> SessionEntryKind {
    match message.role {
        MessageRole::System => SessionEntryKind::System,
        MessageRole::User => SessionEntryKind::User,
        MessageRole::Assistant => SessionEntryKind::Assistant,
        MessageRole::Tool => SessionEntryKind::ToolResult,
    }
}

fn render_message(message: &ConversationMessage) -> String {
    message
        .blocks
        .iter()
        .map(render_block)
        .collect::<Vec<_>>()
        .join("\\n")
}

fn render_block(block: &ContentBlock) -> String {
    match block {
        ContentBlock::Text { text } => text.clone(),
        ContentBlock::ToolUse { id, name, input } => format!("tool_use {id} {name}: {input}"),
        ContentBlock::ToolResult {
            tool_use_id,
            tool_name,
            output,
            is_error,
        } => format!("tool_result {tool_use_id} {tool_name} error={is_error}: {output}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{SessionEntryKind, SessionTree};
    use crate::Session;

    #[test]
    fn migrates_linear_session_messages() {
        let session = Session::new();
        let tree = SessionTree::from_linear_session(&session);
        assert!(tree.active_entry_id().is_none());
    }

    #[test]
    fn appends_and_projects_active_branch() {
        let mut tree = SessionTree::default();
        let first = tree.append(SessionEntryKind::User, "hello");
        tree.append(SessionEntryKind::Assistant, "hi");
        assert_eq!(tree.active_entry_id(), Some("entry-2"));
        assert_eq!(tree.active_branch().len(), 2);
        assert_eq!(
            tree.get(&first).map(|entry| entry.content.as_str()),
            Some("hello")
        );
    }

    #[test]
    fn json_round_trip_preserves_active_branch() {
        let mut tree = SessionTree::default();
        tree.append(SessionEntryKind::User, "hello");
        tree.append(SessionEntryKind::Compaction, "summary");
        let restored = SessionTree::from_json(&tree.to_json().expect("serialize")).expect("parse");
        assert_eq!(restored.active_entry_id(), Some("entry-2"));
        assert_eq!(restored.active_branch().len(), 2);
    }

    #[test]
    fn projects_model_messages_and_skips_runtime_markers() {
        let mut tree = SessionTree::default();
        tree.append(SessionEntryKind::User, "hello");
        tree.record_model_change("model-b");
        tree.append(SessionEntryKind::Assistant, "hi");
        let context = tree.project_active_branch();
        assert_eq!(context.len(), 2);
        assert_eq!(context[0].role, "user");
        assert_eq!(context[1].role, "assistant");
    }

    #[test]
    fn fork_changes_active_branch_without_deleting_history() {
        let mut tree = SessionTree::default();
        let root = tree.append(SessionEntryKind::User, "root");
        tree.append(SessionEntryKind::Assistant, "old branch");
        tree.fork(&root).expect("root exists");
        tree.append(SessionEntryKind::Assistant, "new branch");
        assert_eq!(
            tree.active_branch()
                .last()
                .map(|entry| entry.content.as_str()),
            Some("new branch")
        );
        assert_eq!(
            tree.get("entry-2").map(|entry| entry.content.as_str()),
            Some("old branch")
        );
    }
}
