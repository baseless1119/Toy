use runtime::{ContentBlock, ConversationMessage, Session, SessionTree};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) struct Project(pub(crate) PathBuf);
impl Project {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "toy-gui-state-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("project");
        Self(path)
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn branched() -> (SessionTree, String) {
    let mut session = Session::new();
    session.messages = vec![
        ConversationMessage::user_text("root"),
        ConversationMessage::assistant(vec![ContentBlock::Text {
            text: "answer".into(),
        }]),
    ];
    let mut tree = SessionTree::from_linear_session(&session);
    let tip = tree.active_entry_id().expect("tip").to_owned();
    tree.append_system_event("unselected");
    tree.fork(&tip).expect("fork");
    tree.append_system_event("selected");
    (tree, tip)
}

pub(crate) fn completed(mut tree: SessionTree) -> SessionTree {
    tree.append_message(&ConversationMessage::user_text("new user"));
    tree.append_message(&ConversationMessage::assistant(vec![
        ContentBlock::Text {
            text: "canonical assistant text".into(),
        },
        ContentBlock::ToolUse {
            id: "provider-id".into(),
            name: "echo".into(),
            input: "{\"actual\":true}".into(),
        },
    ]));
    tree.append_message(&ConversationMessage::tool_result(
        "provider-id",
        "echo",
        "full-output".repeat(10_000),
        true,
    ));
    tree
}
