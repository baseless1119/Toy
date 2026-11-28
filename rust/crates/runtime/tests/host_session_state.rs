use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use runtime::{CompactionConfig, ContentBlock, ConversationMessage, Session, SessionTree};

struct Project(PathBuf);
impl Project {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "toy-host-state-{}-{}",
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
fn messages() -> Vec<ConversationMessage> {
    vec![
        ConversationMessage::user_text("question"),
        ConversationMessage::assistant(vec![
            ContentBlock::Text {
                text: "calling".into(),
            },
            ContentBlock::ToolUse {
                id: "real-id".into(),
                name: "echo".into(),
                input: "{\"line\":\"a\\nb\"}".into(),
            },
        ]),
        ConversationMessage::tool_result("real-id", "echo", "complete\noutput", false),
        ConversationMessage::assistant(vec![ContentBlock::Text {
            text: "answer".into(),
        }]),
    ]
}
fn branched() -> (SessionTree, String) {
    let mut session = Session::new();
    session.messages = messages();
    let mut tree = SessionTree::from_linear_session(&session);
    let original = tree.active_entry_id().expect("tip").to_owned();
    tree.append_system_event("other branch");
    tree.fork(&original).expect("fork");
    tree.append_system_event("selected branch");
    (tree, original)
}

#[test]
fn external_paths_restore_authoritative_tree_without_a_linear_export() {
    let project = Project::new();
    let path = project.0.join("outside-managed-store.json");
    let (mut tree, original) = branched();
    let saved = runtime::save_session_state_to_path(&path, &mut tree).expect("save");
    assert_eq!(
        runtime::session_tree_path_for(&path).expect("path"),
        project.0.join("outside-managed-store.tree.json")
    );
    std::fs::remove_file(&path).expect("remove export");
    let (loaded, mut loaded_tree) =
        runtime::load_session_state_from_path(&path).expect("tree only");
    assert_eq!(loaded, saved);
    assert_eq!(loaded_tree, tree);
    loaded_tree.fork(&original).expect("old tip");
    assert_eq!(
        loaded_tree.restore_session().expect("old branch").messages,
        messages()
    );
    std::fs::write(&path, "not JSON").expect("bad export");
    assert_eq!(
        runtime::load_session_state_from_path(&path)
            .expect("ignore export")
            .0,
        saved
    );
}

#[test]
fn legacy_non_json_filenames_have_distinct_sidecars() {
    let project = Project::new();
    for name in ["state", "state.backup", "state.json"] {
        let path = project.0.join(name);
        let mut session = Session::new();
        session.messages.push(ConversationMessage::user_text(name));
        session.save_to_path(&path).expect("legacy export");
        let (_, mut tree) = runtime::load_session_state_from_path(&path).expect("migration");
        tree.append_system_event(name);
        runtime::save_session_state_to_path(&path, &mut tree).expect("save");
        assert!(runtime::session_tree_path_for(&path)
            .expect("sidecar")
            .is_file());
        assert_eq!(
            runtime::load_session_state_from_path(&path)
                .expect("reload")
                .1,
            tree
        );
    }
    assert!(project
        .0
        .join(".toy-session-trees/state.tree.json")
        .is_file());
    assert!(project
        .0
        .join(".toy-session-trees/state.backup.tree.json")
        .is_file());
    assert!(project.0.join("state.tree.json").is_file());
}

#[test]
fn list_deduplicates_tree_only_sessions_and_never_falls_back_from_bad_trees() {
    let project = Project::new();
    let (mut tree, _) = branched();
    runtime::save_session_state(&project.0, "seed", &mut tree).expect("save");
    assert_eq!(runtime::list_sessions(&project.0).expect("list").len(), 1);
    let export = runtime::sessions_dir(&project.0).join("seed.json");
    std::fs::remove_file(&export).expect("tree only");
    let summaries = runtime::list_sessions(&project.0).expect("tree-only list");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].id, "seed");
    assert_eq!(
        summaries[0].message_count,
        tree.restore_session().expect("projection").messages.len()
    );
    std::fs::write(&export, Session::new().to_json().render()).expect("stale export");
    std::fs::write(
        runtime::session_tree_path(&project.0, "seed").expect("path"),
        "broken",
    )
    .expect("break tree");
    assert!(runtime::load_session_state(&project.0, "seed").is_err());
    assert_eq!(
        runtime::list_sessions(&project.0).expect("bad entries omitted"),
        Vec::new()
    );
}

#[test]
fn host_edits_metadata_and_compaction_preserve_other_branches_and_archive() {
    let (mut tree, original) = branched();
    let before = tree.clone();
    let mut meta = tree.restore_session().expect("projection").meta;
    meta.title = Some("renamed".into());
    tree.update_metadata(meta).expect("rename");
    let config = CompactionConfig {
        preserve_recent_messages: 1,
        preserve_recent_tokens: 0,
        max_estimated_tokens: 0,
    };
    let compacted = tree.apply_compaction(config).expect("compact");
    assert!(compacted.removed_message_count > 0);
    let archive = compacted.compacted_session.archived;
    let edited = tree
        .replace_active_messages(vec![ConversationMessage::user_text("edited")])
        .expect("revision");
    assert_eq!(edited.archived, archive);
    assert_eq!(edited.meta.title.as_deref(), Some("renamed"));
    tree.fork(&original).expect("old tip");
    assert_eq!(
        tree.restore_session().expect("old context").messages,
        messages()
    );
    assert_eq!(tree.branches().len(), before.branches().len() + 1);
}

#[test]
fn rejected_host_edits_and_compaction_leave_the_entire_tree_unchanged() {
    let (mut tree, _) = branched();
    let before = tree.clone();
    assert!(tree
        .replace_active_messages(messages()[..2].to_vec())
        .is_err());
    assert_eq!(tree, before);
    tree.append_message(&ConversationMessage::assistant(vec![
        ContentBlock::ToolUse {
            id: "unfinished".into(),
            name: "echo".into(),
            input: "{}".into(),
        },
    ]));
    let before = tree.clone();
    assert!(tree.apply_compaction(CompactionConfig::default()).is_err());
    assert_eq!(tree, before);
}

#[test]
fn sidecars_cannot_be_used_as_linear_targets_or_managed_ids() {
    let project = Project::new();
    for name in ["seed.tree.json", "seed.TREE.JSON"] {
        let path = project.0.join(name);
        assert!(runtime::load_session_state_from_path(&path).is_err());
        assert!(runtime::save_session_state_to_path(&path, &mut branched().0).is_err());
    }
    for id in ["seed.tree", "seed.TREE"] {
        assert!(runtime::session_tree_path(&project.0, id).is_err());
    }
    assert_eq!(
        runtime::session_tree_path_for(&project.0.join("seed.JSON")).expect("uppercase JSON"),
        project.0.join("seed.tree.json")
    );
}
