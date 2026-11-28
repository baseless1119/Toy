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
