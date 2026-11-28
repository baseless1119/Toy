use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use runtime::{CompactionConfig, ContentBlock, ConversationMessage, Session, SessionTree};

pub mod http;

use crate::session_map::SessionStore;
use crate::session_owner::SessionOwner;

pub struct Project(pub PathBuf);
impl Project {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "toy-feishu-tree-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).expect("project");
        Self(root)
    }
    pub fn map_path(&self) -> PathBuf {
        self.0.join("feishu_sessions.json")
    }
    pub fn owner(&self) -> SessionOwner {
        SessionOwner::new(
            self.0.clone(),
            SessionStore::load(Some(self.map_path())).expect("routes"),
        )
    }
    pub fn export(&self, id: &str) -> PathBuf {
        runtime::sessions_dir(&self.0).join(format!("{id}.json"))
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn text(value: &str) -> ConversationMessage {
    ConversationMessage::assistant(vec![ContentBlock::Text { text: value.into() }])
}

pub fn rich_tree() -> (SessionTree, String, Vec<ConversationMessage>) {
    let messages = vec![
        ConversationMessage::user_text("original question"),
        ConversationMessage::assistant(vec![ContentBlock::ToolUse {
            id: "historical-real-id".into(),
            name: "echo".into(),
            input: "{}".into(),
        }]),
        ConversationMessage::tool_result("historical-real-id", "echo", "original output", false),
        text("original answer"),
    ];
    let mut session = Session::new();
    session.messages = messages.clone();
    session.meta.title = Some("preserved title".into());
    let mut tree = SessionTree::from_linear_session(&session);
    let old_tip = tree.active_entry_id().expect("tip").to_owned();
    tree.append_system_event("non-selected branch");
    tree.fork(&old_tip).expect("fork");
    tree.record_model_change("disk-model-is-not-authorization");
    let compacted = tree
        .apply_compaction(CompactionConfig {
            preserve_recent_messages: 1,
            preserve_recent_tokens: 0,
            max_estimated_tokens: 0,
        })
        .expect("compaction");
    assert!(compacted.removed_message_count > 0);
    tree.replace_active_messages(vec![
        ConversationMessage::user_text("edited context"),
        text("edited answer"),
    ])
    .expect("typed revision");
    (tree, old_tip, messages)
}
