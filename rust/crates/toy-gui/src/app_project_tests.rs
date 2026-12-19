use super::*;

#[test]
fn removing_active_project_keeps_files_and_its_background_worker() {
    let project = Project::new();
    let mut app = app(&project);
    app.remember_workspace(&project.0);
    let path = project.0.to_string_lossy().into_owned();
    app.settings.recent_projects = vec![path.clone()];
    app.settings.last_project = path.clone();
    app.settings.collapsed_projects = vec![path];
    app.input = "unsent draft".into();
    let tx = task(&mut app, &project.0, "seed");
    app.detach_project(&project.0);
    assert!(app.projects.is_empty());
    assert_eq!(app.settings.recent_projects, Vec::<String>::new());
    assert_eq!(app.settings.collapsed_projects, Vec::<String>::new());
    assert_eq!(app.settings.last_project, "");
    assert_eq!(app.draft.recent_projects, Vec::<String>::new());
    assert!(app.project_root.is_none());
    assert!(app.current_id.is_none());
    assert_eq!(app.input, "");
    assert!(app.any_turn_running());
    assert!(!app.running);
    let key = (project.0.clone(), "seed".into());
    assert!(!app.turns[&key].cancel.load(Ordering::Acquire));
    assert_eq!(app.input_drafts[&key], "unsent draft");
    assert!(runtime::load_session_state(&project.0, "seed").is_ok());
    drop(tx);
}

#[test]
fn drafts_with_identical_session_ids_are_separate_across_projects() {
    let first = Project::new();
    let second = Project::new();
    let mut app = app(&first);
    let mut tree = branched().0;
    runtime::save_session_state(&second.0, "seed", &mut tree).unwrap();
    app.input = "first project".into();
    app.save_input_draft();
    app.project_root = Some(second.0.clone());
    app.current_id = None;
    app.select_session("seed");
    assert_eq!(app.input, "");
    app.input = "second project".into();
    app.save_input_draft();
    app.project_root = Some(first.0.clone());
    app.current_id = None;
    app.select_session("seed");
    assert_eq!(app.input, "first project");
    app.save_input_draft();
    app.project_root = Some(second.0.clone());
    app.current_id = None;
    app.select_session("seed");
    assert_eq!(app.input, "second project");
}

#[test]
fn session_switch_restores_each_draft_and_keeps_both_workers() {
    let project = Project::new();
    let mut app = app(&project);
    app.input = "first draft".into();
    let first_tx = task(&mut app, &project.0, "seed");
    app.new_session();
    let second_id = app.current_id.clone().unwrap();
    assert_eq!(app.input, "");
    assert!(!app.running);
    app.input = "second draft".into();
    let second_tx = task(&mut app, &project.0, &second_id);
    app.select_session("seed");
    assert_eq!(app.input, "first draft");
    assert!(app.running);
    app.stop_active_turn();
    assert!(app.turns[&(project.0.clone(), "seed".into())]
        .cancel
        .load(Ordering::Acquire));
    assert!(!app.turns[&(project.0.clone(), second_id.clone())]
        .cancel
        .load(Ordering::Acquire));
    app.select_session(&second_id);
    assert_eq!(app.input, "second draft");
    assert_eq!(app.turns.len(), 2);
    app.input.clear();
    app.select_session("seed");
    app.select_session(&second_id);
    assert!(
        app.input.is_empty(),
        "cleared/sent drafts must not reappear"
    );
    drop((first_tx, second_tx));
}

#[test]
fn background_completion_refreshes_its_project_without_switching_the_view() {
    let first = Project::new();
    let second = Project::new();
    let mut app = app(&first);
    let original = app.session.clone();
    app.remember_workspace(&first.0);
    let mut other = branched().0;
    runtime::save_session_state(&second.0, "seed", &mut other).unwrap();
    app.remember_workspace(&second.0);
    let before = app.projects[1].sessions[0].message_count;
    let first_tx = task(&mut app, &first.0, "seed");
    let second_tx = task(&mut app, &second.0, "seed");
    let mut finished = completed(other);
    runtime::save_session_state(&second.0, "seed", &mut finished).unwrap();
    second_tx
        .send(UiEvent::SessionFinished {
            tree: Some(finished),
            error: None,
            save_error: None,
        })
        .unwrap();
    app.poll_worker(&egui::Context::default());
    assert_eq!(app.project_root.as_ref(), Some(&first.0));
    assert_eq!(app.session, original);
    assert!(app.projects[1].sessions[0].message_count > before);
    assert_eq!(app.turns.len(), 1);
    assert!(app.running);
    drop(first_tx);
}

#[test]
fn loading_project_list_deduplicates_aliases_and_retains_unavailable_projects() {
    let project = Project::new();
    let root = project.0.canonicalize().unwrap();
    let alias = project.0.join(".");
    let missing = project.0.join("missing");
    let mut app = app(&project);
    app.settings.recent_projects = vec![
        root.to_string_lossy().into_owned(),
        alias.to_string_lossy().into_owned(),
        missing.to_string_lossy().into_owned(),
    ];
    app.settings.collapsed_projects = vec![alias.to_string_lossy().into_owned()];
    app.load_project_list();
    assert_eq!(app.projects.len(), 2);
    assert_eq!(app.projects[0].sessions[0].id, "seed");
    assert!(app.projects[1].error.is_some());
    assert_eq!(app.settings.recent_projects.len(), 2);
    assert!(app
        .settings
        .collapsed_projects
        .contains(&root.to_string_lossy().into_owned()));
    assert_eq!(app.draft.recent_projects, app.settings.recent_projects);
}

#[test]
fn invalid_project_does_not_discard_the_current_session_or_input() {
    let project = Project::new();
    let mut app = app(&project);
    let original = app.session.clone();
    app.input = "keep draft".into();
    assert!(!app.open_project(&project.0.join("missing")));
    assert_eq!(app.session, original);
    assert_eq!(app.input, "keep draft");
    assert!(app.open_project_error.is_some());
}

#[test]
fn cancelled_or_closed_folder_picker_keeps_the_current_project() {
    let project = Project::new();
    let mut app = app(&project);
    let original = app.project_root.clone();
    app.open_project_open = true;
    let (tx, rx) = mpsc::channel();
    app.project_picker = Some(rx);
    tx.send(None).unwrap();
    app.poll_project_picker(&egui::Context::default());
    assert!(app.project_picker.is_none());
    assert!(app.open_project_open);
    assert_eq!(app.project_root, original);

    let (tx, rx) = mpsc::channel();
    app.project_picker = Some(rx);
    app.open_project_open = false;
    tx.send(Some(project.0.join("missing"))).unwrap();
    app.poll_project_picker(&egui::Context::default());
    assert_eq!(app.project_root, original);
    assert!(!app.open_project_open);
    assert!(app.open_project_error.is_none());
}

#[test]
fn relocating_missing_project_migrates_pending_sessions_and_preserves_order() {
    let first = Project::new();
    let relocated = Project::new();
    let last = Project::new();
    let missing = first.0.join("gone-project");
    let mut app = app(&first);
    app.settings.recent_projects = vec![
        first.0.to_string_lossy().into_owned(),
        missing.to_string_lossy().into_owned(),
        last.0.to_string_lossy().into_owned(),
    ];
    app.load_project_list();

    let mut pending_session = runtime::Session::new();
    pending_session
        .messages
        .push(runtime::ConversationMessage::user_text(
            "unsaved pending body needle",
        ));
    let pending_tree = runtime::SessionTree::from_linear_session(&pending_session);
    app.session_cache
        .remember_failure(&missing, "pending-1", pending_tree);
    assert_eq!(app.session_cache.pending_count_for(&missing), 1);

    app.begin_relocate_project(&missing);
    assert_eq!(
        app.pending_relocate_project.as_deref(),
        Some(missing.as_path())
    );
    assert!(app.open_project_open);

    // Invalid destination must preserve the missing entry and pending session.
    assert!(!app.relocate_project(&missing, &first.0.join("still-missing")));
    assert_eq!(app.session_cache.pending_count_for(&missing), 1);
    assert!(app.projects.iter().any(|project| project.root == missing));
    assert!(app.open_project_error.is_some());

    // Valid destination migrates the pending session and replaces the slot in place.
    assert!(app.relocate_project(&missing, &relocated.0));
    let relocated_canon = relocated.0.canonicalize().unwrap();
    assert_eq!(app.pending_relocate_project, None);
    assert_eq!(app.session_cache.pending_count_for(&missing), 0);
    assert_eq!(app.project_root.as_deref(), Some(relocated_canon.as_path()));
    assert_eq!(app.projects[1].root, relocated_canon);
    assert_eq!(app.settings.recent_projects.len(), 3);
    assert!(app.status.contains("迁移 1 个暂存会话"));

    let listed = runtime::list_sessions(&relocated_canon).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title, "unsaved pending body needle");
}

#[test]
fn cancelling_relocate_leaves_projects_unchanged() {
    let project = Project::new();
    let missing = project.0.join("missing");
    let mut app = app(&project);
    app.settings.recent_projects = vec![missing.to_string_lossy().into_owned()];
    app.load_project_list();
    app.begin_relocate_project(&missing);
    app.cancel_relocate_project();
    assert_eq!(app.pending_relocate_project, None);
    assert!(!app.open_project_open);
    assert!(app.open_project_error.is_none());
    assert_eq!(app.projects.len(), 1);
    assert_eq!(app.projects[0].root, missing);
}

#[test]
fn fork_pending_sessions_to_current_exports_into_active_project() {
    let project = Project::new();
    let missing = project.0.join("missing");
    let mut app = app(&project);
    app.remember_workspace(&project.0);
    let mut pending = runtime::Session::new();
    pending
        .messages
        .push(runtime::ConversationMessage::user_text(
            "recovered from cache",
        ));
    app.session_cache.remember_failure(
        &missing,
        "lost-id",
        runtime::SessionTree::from_linear_session(&pending),
    );
    app.fork_pending_sessions_to_current(&missing);
    assert_eq!(app.session_cache.pending_count_for(&missing), 0);
    assert!(app
        .sessions
        .iter()
        .any(|summary| summary.title == "recovered from cache"));
    assert!(app.status.contains("移入当前项目"));
}

#[test]
fn body_search_cache_finds_persisted_and_pending_messages() {
    let project = Project::new();
    let mut app = app(&project);
    let mut session = runtime::Session::new();
    session
        .messages
        .push(runtime::ConversationMessage::user_text("普通对话标题"));
    session
        .messages
        .push(runtime::ConversationMessage::assistant(vec![
            runtime::ContentBlock::Text {
                text: "答案中包含 UniqueBodyToken".into(),
            },
        ]));
    let mut tree = runtime::SessionTree::from_linear_session(&session);
    runtime::save_session_state(&project.0, "body-1", &mut tree).unwrap();
    app.remember_workspace(&project.0);

    let mut pending = runtime::Session::new();
    pending
        .messages
        .push(runtime::ConversationMessage::user_text("PendingOnlyMarker"));
    app.session_cache.remember_failure(
        &project.0,
        "pending-hit",
        runtime::SessionTree::from_linear_session(&pending),
    );

    app.refresh_session_body_matches("uniquebodytoken");
    assert!(app
        .session_body_snippet(&project.0, "body-1")
        .is_some_and(|snippet| snippet.contains("UniqueBodyToken")));

    app.refresh_session_body_matches("pendingonlymarker");
    assert!(app
        .session_body_snippet(&project.0, "pending-hit")
        .is_some_and(|snippet| snippet.contains("PendingOnlyMarker")));

    app.refresh_session_body_matches("");
    assert!(app.session_body_snippet(&project.0, "body-1").is_none());
}
