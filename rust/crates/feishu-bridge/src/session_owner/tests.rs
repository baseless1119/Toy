use std::fs;

use runtime::{ConversationMessage, Session, SessionTree};

use crate::session_map::SessionStore;
use crate::test_support::{rich_tree, Project};

#[test]
fn candidate_is_tree_backed_before_chat_route_is_installed() {
    let project = Project::new();
    let (id, tree) = project.owner().for_chat("chat").expect("new");
    assert_eq!(
        runtime::load_session_state(&project.0, &id)
            .expect("saved")
            .1,
        tree
    );
    assert_eq!(
        SessionStore::load(Some(project.map_path()))
            .expect("routes")
            .get("chat"),
        Some(id.as_str())
    );
}

#[test]
fn tree_only_and_stale_exports_restore_all_history() {
    let project = Project::new();
    let mut owner = project.owner();
    let (id, _) = owner.for_chat("chat").expect("new");
    let (tree, old_tip, original) = rich_tree();
    let saved = owner.checkpoint(&id, tree).expect("save");
    let expected = runtime::load_session_state(&project.0, &id)
        .expect("load")
        .1;
    fs::remove_file(project.export(&id)).expect("tree only");
    let mut restarted = project.owner();
    assert_eq!(restarted.for_chat("chat").expect("tree only").1, expected);
    fs::write(project.export(&id), "broken export").expect("stale export");
    let (_, mut loaded) = restarted.for_chat("chat").expect("ignore export");
    assert_eq!(loaded.restore_session().expect("projection"), saved);
    assert_ne!(saved.archived, Vec::<ConversationMessage>::new());
    loaded.fork(&old_tip).expect("old tip retained");
    assert_eq!(
        loaded.restore_session().expect("old context").messages,
        original
    );
}

#[test]
fn broken_or_missing_mapped_state_never_creates_a_replacement() {
    let project = Project::new();
    let mut owner = project.owner();
    let (id, _) = owner.for_chat("chat").expect("new");
    let mapping = fs::read(project.map_path()).expect("mapping");
    let path = runtime::session_tree_path(&project.0, &id).expect("path");
    fs::write(&path, "bad tree").expect("corrupt tree");
    assert!(owner.for_chat("chat").is_err());
    assert_eq!(fs::read(&path).expect("unchanged"), b"bad tree");
    assert_eq!(
        fs::read(project.map_path()).expect("unchanged map"),
        mapping
    );
    fs::remove_file(path).expect("remove tree");
    fs::remove_file(project.export(&id)).expect("remove export");
    assert!(owner.for_chat("chat").is_err());
    assert_eq!(
        fs::read(project.map_path()).expect("unchanged map"),
        mapping
    );
}

#[test]
fn legacy_without_tree_migrates_on_checkpoint_not_by_flattening_a_tree() {
    let project = Project::new();
    let (id, mut session) = runtime::create_session(&project.0, None).expect("legacy");
    session
        .messages
        .push(ConversationMessage::user_text("legacy"));
    runtime::save_session(&project.0, &id, &mut session).expect("export");
    let mut routes = SessionStore::load(Some(project.map_path())).expect("routes");
    routes.bind("chat", &id).expect("bind");
    let mut owner = project.owner();
    let (_, tree) = owner.for_chat("chat").expect("migrate in memory");
    assert_eq!(tree.restore_session().expect("restore"), session);
    assert!(!runtime::session_tree_path(&project.0, &id)
        .expect("path")
        .exists());
    let saved = owner.checkpoint(&id, tree).expect("persist migration");
    fs::remove_file(project.export(&id)).expect("tree only");
    assert_eq!(
        project
            .owner()
            .for_chat("chat")
            .expect("restart")
            .1
            .restore_session()
            .expect("restore"),
        saved
    );
}

fn pending_tree() -> SessionTree {
    let mut tree = SessionTree::from_linear_session(&Session::new());
    tree.append_message(&ConversationMessage::user_text("not on old disk"));
    tree
}

#[test]
fn tree_write_failure_retains_memory_and_blocks_new_until_retry_succeeds() {
    let project = Project::new();
    let mut owner = project.owner();
    let (id, _) = owner.for_chat("chat").expect("new");
    let path = runtime::session_tree_path(&project.0, &id).expect("path");
    fs::remove_file(&path).expect("remove tree");
    fs::create_dir(&path).expect("block tree write");
    let pending = pending_tree();
    assert!(owner.checkpoint(&id, pending.clone()).is_err());
    let retained = owner.for_chat("chat").expect("retain memory").1;
    // Persistence updates metadata before trying I/O. Compare the ENTIRE tree
    // after accounting for that documented metadata change, not flattened text.
    let mut expected = pending.clone();
    expected
        .update_metadata(retained.restore_session().expect("retained").meta)
        .expect("save metadata");
    assert_eq!(retained, expected);
    assert!(owner.new_session("chat").is_err());
    assert_eq!(project.owner().routes.get("chat"), Some(id.as_str()));
    fs::remove_dir(path).expect("repair");
    let (next_id, _) = owner.new_session("chat").expect("save old then switch");
    assert_ne!(next_id, id);
    assert_eq!(
        runtime::load_session_state(&project.0, &id)
            .expect("old saved")
            .0
            .messages,
        pending.restore_session().expect("pending").messages
    );
}

#[test]
fn export_failure_retains_memory_and_other_chats_do_not_replace_it() {
    let project = Project::new();
    let mut owner = project.owner();
    let (id, _) = owner.for_chat("first").expect("first");
    fs::remove_file(project.export(&id)).expect("remove export");
    fs::create_dir(project.export(&id)).expect("block export");
    let pending = pending_tree();
    assert!(owner.checkpoint(&id, pending.clone()).is_err());
    let (_, durable) = runtime::load_session_state(&project.0, &id).expect("tree succeeded");
    assert_eq!(
        durable.restore_session().expect("durable").messages,
        pending.restore_session().expect("pending").messages
    );
    let (other, _) = owner.for_chat("second").expect("other chat remains usable");
    assert_ne!(other, id);
    let (same, mut continued) = owner.for_chat("first").expect("cached");
    assert_eq!(same, id);
    continued.append_message(&ConversationMessage::user_text("continued from memory"));
    fs::remove_dir(project.export(&id)).expect("repair export");
    let saved = owner.checkpoint(&id, continued).expect("accumulated save");
    assert_eq!(saved.messages.len(), 2);
    assert_eq!(
        project
            .owner()
            .for_chat("first")
            .expect("restart")
            .1
            .restore_session()
            .expect("restore"),
        saved
    );
}

#[test]
fn failed_mapping_write_does_not_install_candidate_or_report_success() {
    let project = Project::new();
    let mut owner = project.owner();
    let (old, _) = owner.for_chat("chat").expect("old");
    fs::remove_file(project.map_path()).expect("remove map");
    fs::create_dir(project.map_path()).expect("block map write");
    assert!(owner
        .new_session("chat")
        .expect_err("cannot bind")
        .contains("未切换"));
    assert_eq!(owner.for_chat("chat").expect("old route retained").0, old);
    assert!(owner.for_chat("unmapped").is_err());
    assert!(owner.routes.get("unmapped").is_none());
    assert_eq!(owner.routes.get("chat"), Some(old.as_str()));
}

#[test]
fn corrupt_unreadable_or_unlocatable_mapping_fails_closed() {
    let project = Project::new();
    assert!(SessionStore::load(None).is_err());
    fs::write(project.map_path(), "not JSON").expect("bad map");
    assert!(SessionStore::load(Some(project.map_path())).is_err());
    fs::remove_file(project.map_path()).expect("remove");
    fs::create_dir(project.map_path()).expect("directory not file");
    assert!(SessionStore::load(Some(project.map_path())).is_err());
}
