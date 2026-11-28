use super::*;

#[test]
fn edited_user_creates_child_without_changing_parent_or_original_tree_nodes() {
    let project = Project::new();
    let mut app = app(&project);
    let parent = app.session_tree.clone().unwrap();
    let parent_json = parent.to_json().unwrap();
    let old_tip = parent.active_entry_id().unwrap().to_owned();
    app.begin_edit_message(0);
    app.edit_buffer = "new question".into();
    app.save_edit_message();
    let child_id = app.current_id.clone().unwrap();
    assert_ne!(child_id, "seed");
    assert_eq!(
        app.session.as_ref().unwrap().meta.parent_id.as_deref(),
        Some("seed")
    );
    assert_eq!(app.session.as_ref().unwrap().meta.fork_index, Some(0));
    assert_eq!(app.input, "new question"); // Missing token leaves input available, no remote request.
    assert_eq!(app.session.as_ref().unwrap().messages, []);
    assert_eq!(
        runtime::load_session_state(&project.0, "seed")
            .unwrap()
            .1
            .to_json()
            .unwrap(),
        parent_json
    );
    let mut child = runtime::load_session_state(&project.0, &child_id)
        .unwrap()
        .1;
    child.fork(&old_tip).unwrap();
    assert_eq!(
        child.restore_session().unwrap().messages,
        parent.restore_session().unwrap().messages
    );
    app.select_session("seed");
    assert_eq!(app.session_tree.as_ref().unwrap(), &parent);
}

#[test]
fn editing_later_user_keeps_exact_prefix_and_completed_tool_payloads() {
    let project = Project::new();
    let mut app = app(&project);
    let mut tree = completed(app.session_tree.clone().unwrap());
    let before = tree.restore_session().unwrap();
    tree.append_message(&ConversationMessage::user_text("old later question"));
    tree.append_message(&ConversationMessage::assistant(vec![ContentBlock::Text {
        text: "old later answer".into(),
    }]));
    let (_, saved) = app.session_cache.save(&project.0, "seed", &tree).unwrap();
    app.select_session("seed");
    app.begin_edit_message(before.messages.len());
    app.edit_buffer = "edited later question".into();
    app.save_edit_message();
    assert_ne!(app.current_id.as_deref(), Some("seed"));
    assert_eq!(app.session.as_ref().unwrap().messages, before.messages);
    assert_eq!(app.input, "edited later question");
    assert_eq!(
        runtime::load_session_state(&project.0, "seed").unwrap().1,
        saved
    );
}

#[test]
fn edited_branch_save_failure_keeps_parent_and_editor_without_dispatch() {
    let project = Project::new();
    let mut app = app(&project);
    let parent = app.session_tree.clone().unwrap();
    let sessions = runtime::sessions_dir(&project.0);
    std::fs::remove_dir_all(&sessions).unwrap();
    std::fs::write(&sessions, "block directory").unwrap();
    app.begin_edit_message(0);
    app.edit_buffer = "do not lose this".into();
    app.save_edit_message();
    assert_eq!(app.current_id.as_deref(), Some("seed"));
    assert_eq!(app.session_tree.as_ref(), Some(&parent));
    assert_eq!(app.editing_message, Some(0));
    assert_eq!(app.edit_buffer, "do not lose this");
    assert!(app
        .edit_error
        .as_ref()
        .unwrap()
        .contains("保存编辑分支失败"));
    assert!(app.turns.is_empty());
}
