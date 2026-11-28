use super::*;
use crate::test_support::{branched, completed, Project};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Sender};

#[path = "app_batch_tests.rs"]
mod batch_tests;
#[path = "app_edit_tests.rs"]
mod edit_tests;
#[path = "app_framework_tests.rs"]
mod framework_tests;
#[path = "app_plan_tests.rs"]
mod plan_tests;
#[path = "app_project_tests.rs"]
mod project_tests;

fn app(project: &Project) -> ToyApp {
    let mut app = ToyApp::empty(Settings {
        auto_compact_tokens: 0,
        ..Settings::default()
    });
    let (mut tree, _) = branched();
    runtime::save_session_state(&project.0, "seed", &mut tree).expect("save");
    app.project_root = Some(project.0.clone());
    app.reload_sessions();
    app.select_session("seed");
    app
}
#[test]
fn automatic_capacity_replaces_legacy_window_in_percent_and_turn_budget() {
    let mut app = ToyApp::empty(Settings {
        model: "glm-4.6".into(),
        context_window: 999_999,
        ..Settings::default()
    });
    app.last_usage.input_tokens = 50_000;
    app.last_usage.cache_read_input_tokens = 50_000;
    assert_eq!(app.context_capacity().tokens, Some(200_000));
    assert_eq!(app.context_percent(), Some(50.0));
    assert_eq!(app.turn_settings().context_window, 200_000);
    assert_eq!(
        app.settings.context_window, 999_999,
        "discovery never rewrites saved settings"
    );
    app.settings.model = "unknown".into();
    assert_eq!(
        app.context_percent(),
        None,
        "never divide by an invented capacity"
    );
    assert_eq!(app.turn_settings().context_window, 32_768);
}

#[test]
fn automatic_budgets_ignore_bad_legacy_settings_and_keep_long_context() {
    let mut app = ToyApp::empty(Settings {
        model: "gpt-4.1".into(),
        max_tokens: 1,
        auto_compact_tokens: 1,
        context_window: 1,
        protocol: api::ApiProtocol::OpenAi,
        ..Settings::default()
    });
    let effective = app.turn_settings();
    assert_eq!(effective.context_window, 1_047_576);
    assert_eq!(effective.max_tokens, 32_768);
    assert!(effective.auto_compact_tokens > 800_000);
    let mut session = runtime::Session::new();
    for _ in 0..10 {
        session
            .messages
            .push(ConversationMessage::user_text("x".repeat(40_000)));
    }
    app.session = Some(session);
    assert!(
        !app.auto_compact_if_needed(),
        "100K history must not compact under a 1M window"
    );
    app.settings.max_tokens = u32::MAX;
    app.settings.auto_compact_tokens = u32::MAX;
    assert_eq!(app.turn_settings().max_tokens, effective.max_tokens);
    assert_eq!(
        app.turn_settings().auto_compact_tokens,
        effective.auto_compact_tokens
    );
}

#[test]
fn automatic_compaction_cannot_be_disabled_by_old_zero_threshold() {
    let project = Project::new();
    let mut app = app(&project);
    app.settings.model = "gpt-4o".into();
    app.settings.protocol = api::ApiProtocol::OpenAi;
    let mut messages = Vec::new();
    for _ in 0..12 {
        messages.push(ConversationMessage::user_text("x".repeat(40_000)));
    }
    app.replace_messages(messages).expect("revision");
    assert!(app.auto_compact_if_needed());
    assert_ne!(
        app.session.as_ref().unwrap().archived,
        Vec::<ConversationMessage>::new()
    );
    assert!(
        !app.auto_compact_if_needed(),
        "compaction must not repeatedly compact its own result"
    );
}

#[test]
fn codex_never_uses_unknown_local_capacity_to_compact_remote_context() {
    let mut app = ToyApp::empty(Settings {
        protocol: api::ApiProtocol::CodexAppServer,
        model: "codex-app-server".into(),
        auto_compact_tokens: 1,
        ..Settings::default()
    });
    let mut session = runtime::Session::new();
    for _ in 0..10 {
        session
            .messages
            .push(ConversationMessage::user_text("x".repeat(40_000)));
    }
    app.session = Some(session.clone());
    assert!(!app.auto_compact_if_needed());
    assert_eq!(app.session, Some(session));
    assert_eq!(app.context_percent(), None);
    assert_eq!(
        app.context_capacity().source,
        crate::context_capacity::Source::Remote
    );
    assert!(!app.context_capacity().description().contains("32768"));
}

fn task(app: &mut ToyApp, root: &std::path::Path, id: &str) -> Sender<UiEvent> {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    app.turns.insert(
        (root.to_owned(), id.into()),
        RunningTurn {
            model_key: String::new(),
            project_root: root.to_owned(),
            session_id: id.into(),
            session_title: "test".into(),
            pending_user: Some("display-only user".into()),
            stream_text: "truncated UI text".into(),
            live_phases: Vec::new(),
            stream_thinking: String::new(),
            live_tools: vec![LiveTool {
                name: "fake-display-tool".into(),
                input: "{}".into(),
                output: Some(("truncated UI output".into(), false)),
            }],
            started: std::time::Instant::now(),
            control: TurnControl::new(cancel.clone()),
            cancel,
            receipts: Vec::new(),
            rx,
        },
    );
    app.sync_running();
    tx
}

#[test]
fn stop_and_agent_error_keep_receiver_until_canonical_completion() {
    let project = Project::new();
    let mut app = app(&project);
    let initial = app.session.clone().expect("session");
    let tx = task(&mut app, &project.0, "seed");
    app.stop_active_turn();
    assert!(app.running);
    assert!(app
        .current_turn()
        .expect("still tracked")
        .cancel
        .load(Ordering::Acquire));
    assert_eq!(
        runtime::load_session_state(&project.0, "seed")
            .expect("disk")
            .0,
        initial
    );
    tx.send(UiEvent::Agent(runtime::AgentEvent::AgentError(
        "cancelled".into(),
    )))
    .expect("diagnostic");
    tx.send(UiEvent::Agent(runtime::AgentEvent::AgentEnd))
        .expect("agent end");
    app.poll_worker(&egui::Context::default());
    assert_eq!(app.turns.len(), 1);
    assert_eq!(app.session, Some(initial));
    let mut final_tree = completed(app.session_tree.clone().expect("tree"));
    let expected =
        runtime::save_session_state(&project.0, "seed", &mut final_tree).expect("worker save");
    tx.send(UiEvent::SessionFinished {
        tree: Some(final_tree.clone()),
        error: Some("cancelled".into()),
        save_error: None,
    })
    .expect("final event");
    app.poll_worker(&egui::Context::default());
    assert!(!app.running);
    assert_eq!(app.turns.len(), 0);
    assert_eq!(app.session, Some(expected));
    assert_eq!(app.session_tree, Some(final_tree));
    let session = runtime::load_session_state(&project.0, "seed")
        .expect("saved")
        .0;
    assert!(session.messages.iter().flat_map(|message| &message.blocks).any(|block| matches!(block, ContentBlock::ToolResult { tool_use_id, output, is_error: true, .. } if tool_use_id == "provider-id" && output == &"full-output".repeat(10_000))));
}

#[test]
fn identical_session_ids_in_different_projects_are_independent() {
    let first = Project::new();
    let second = Project::new();
    let mut app = app(&first);
    let original = app.session.clone();
    let first_tx = task(&mut app, &first.0, "seed");
    let second_tx = task(&mut app, &second.0, "seed");
    let mut other = completed(branched().0);
    runtime::save_session_state(&second.0, "seed", &mut other).expect("worker save");
    second_tx
        .send(UiEvent::SessionFinished {
            tree: Some(other),
            error: None,
            save_error: None,
        })
        .expect("second finish");
    app.poll_worker(&egui::Context::default());
    assert_eq!(app.session, original);
    assert_eq!(app.turns.len(), 1);
    assert!(app.running);
    assert!(app.is_session_running("seed"));
    drop(first_tx);
}

#[test]
fn exit_cancels_all_projects_and_waits_for_every_final_state() {
    let first = Project::new();
    let second = Project::new();
    let mut app = app(&first);
    let first_tx = task(&mut app, &first.0, "seed");
    let second_tx = task(&mut app, &second.0, "seed");
    app.request_exit();
    assert!(app.exit_pending);
    assert!(app
        .turns
        .values()
        .all(|turn| turn.cancel.load(Ordering::Acquire)));
    assert!(!app.try_finish_exit().expect("still waiting"));
    for (project, tx) in [(&first, first_tx), (&second, second_tx)] {
        let mut tree = completed(branched().0);
        runtime::save_session_state(&project.0, "seed", &mut tree).expect("worker save");
        tx.send(UiEvent::SessionFinished {
            tree: Some(tree),
            error: Some("cancelled".into()),
            save_error: None,
        })
        .expect("finish");
    }
    app.poll_worker(&egui::Context::default());
    assert_eq!(app.turns.len(), 0);
    assert!(app.try_finish_exit().expect("ready only after both"));
    assert_eq!(
        runtime::load_session_state(&second.0, "seed")
            .expect("other project saved")
            .0
            .messages
            .len(),
        6
    );
}

#[test]
fn failed_worker_save_cancels_exit_and_retains_state_across_project_switches() {
    let project = Project::new();
    let mut app = app(&project);
    let _tx = task(&mut app, &project.0, "seed");
    let tree = completed(app.session_tree.clone().expect("tree"));
    let export = runtime::sessions_dir(&project.0).join("seed.json");
    std::fs::remove_file(&export).expect("remove export");
    std::fs::create_dir(&export).expect("blocked target");
    app.request_exit();
    app.finish_turn(
        &(project.0.clone(), "seed".into()),
        Some(tree.clone()),
        Some("cancelled".into()),
        Some("blocked export".into()),
    );
    assert!(!app.exit_pending);
    assert_eq!(app.session_tree, Some(tree.clone()));
    assert_eq!(
        app.session_cache.list(&project.0).expect("pending summary")[0].message_count,
        6
    );
    let other = Project::new();
    let mut other_tree = branched().0;
    runtime::save_session_state(&other.0, "seed", &mut other_tree).expect("other project");
    app.project_root = Some(other.0.clone());
    app.select_session("seed");
    assert_eq!(app.session_tree, Some(other_tree));
    app.project_root = Some(project.0.clone());
    app.select_session("seed");
    assert_eq!(app.session_tree, Some(tree.clone()));
    app.request_exit();
    assert!(app.try_finish_exit().is_err());
    assert_eq!(
        app.session_cache
            .load(&project.0, "seed")
            .expect("memory retained")
            .1,
        tree
    );
    std::fs::remove_dir(&export).expect("user fixes path");
    app.request_exit();
    assert!(app.try_finish_exit().expect("explicit close retries save"));
    assert_eq!(
        runtime::load_session_state(&project.0, "seed")
            .expect("saved")
            .0
            .messages,
        tree.restore_session().expect("expected").messages
    );
}

#[test]
fn edit_delete_rename_and_branch_preserve_original_tree_tips() {
    let project = Project::new();
    let mut app = app(&project);
    let old = app
        .session_tree
        .as_ref()
        .expect("tree")
        .active_entry_id()
        .expect("tip")
        .to_owned();
    let before = app.session.clone().expect("before");
    app.begin_edit_message(1);
    app.edit_buffer = "edited answer".into();
    app.save_edit_message();
    assert!(app.error.is_none(), "{:?}", app.error);
    app.begin_rename_session("seed");
    app.rename_buffer = "new title".into();
    app.save_rename_session();
    assert_eq!(
        app.session.as_ref().expect("renamed").meta.title.as_deref(),
        Some("new title")
    );
    app.delete_message(1);
    let mut tree = app.session_tree.clone().expect("tree");
    tree.fork(&old).expect("original tip retained");
    assert_eq!(
        tree.restore_session().expect("original messages").messages,
        before.messages
    );
    let parent = runtime::load_session_state(&project.0, "seed")
        .expect("parent")
        .1;
    app.branch_from(0);
    assert_ne!(app.current_id.as_deref(), Some("seed"));
    assert_eq!(
        runtime::load_session_state(&project.0, "seed")
            .expect("parent intact")
            .1,
        parent
    );
}

#[test]
fn compaction_and_memory_edit_preserve_archive_and_previous_tips() {
    let project = Project::new();
    let mut app = app(&project);
    let old_tree = app.session_tree.clone().expect("tree");
    let old_tip = old_tree.active_entry_id().expect("tip").to_owned();
    let mut messages = app.session.as_ref().expect("session").messages.clone();
    for _ in 0..6 {
        messages.push(ConversationMessage::user_text("question"));
        messages.push(ConversationMessage::assistant(vec![ContentBlock::Text {
            text: "answer".into(),
        }]));
    }
    app.replace_messages(messages).expect("revision");
    assert!(app.force_compact().is_some());
    let archive = app.session.as_ref().expect("compacted").archived.clone();
    assert_ne!(archive, Vec::<ConversationMessage>::new());
    app.begin_edit_message(0);
    app.edit_buffer = "edited memory".into();
    app.save_edit_message();
    assert!(app.error.is_none(), "{:?}", app.error);
    assert_eq!(app.session.as_ref().expect("edited").archived, archive);
    let mut tree = runtime::load_session_state(&project.0, "seed")
        .expect("saved")
        .1;
    tree.fork(&old_tip).expect("original tip");
    assert_eq!(
        tree.restore_session().expect("old context").messages,
        old_tree.restore_session().expect("before").messages
    );
}

#[test]
fn force_compact_ignores_threshold_after_upstream_overflow() {
    let project = Project::new();
    let mut app = app(&project);
    let mut messages = app.session.as_ref().expect("session").messages.clone();
    for _ in 0..6 {
        messages.push(ConversationMessage::user_text("question"));
        messages.push(ConversationMessage::assistant(vec![ContentBlock::Text {
            text: "answer".into(),
        }]));
    }
    app.replace_messages(messages).expect("revision");
    // A small conversation stays below the automatic model budget.
    assert!(!app.auto_compact_if_needed());
    let removed = app.force_compact().expect("forced compaction");
    assert!(removed > 0);
    assert_ne!(
        app.session.as_ref().expect("compacted").archived,
        Vec::new()
    );
    assert!(app.error.is_none(), "{:?}", app.error);
    let saved = runtime::load_session_state(&project.0, "seed")
        .expect("saved")
        .0;
    assert_eq!(saved.archived, app.session.as_ref().unwrap().archived);
}

#[test]
fn regeneration_keeps_old_answer_in_a_revision_even_if_provider_setup_is_missing() {
    let project = Project::new();
    let mut app = app(&project);
    let before = app.session.as_ref().expect("session").messages.clone();
    let tip = app
        .session_tree
        .as_ref()
        .expect("tree")
        .active_entry_id()
        .expect("tip")
        .to_owned();
    app.regenerate_last();
    assert_eq!(app.input, "root");
    assert!(app.settings_open);
    assert_eq!(
        app.session.as_ref().expect("truncated").messages,
        Vec::<ConversationMessage>::new()
    );
    let mut tree = runtime::load_session_state(&project.0, "seed")
        .expect("saved revision")
        .1;
    tree.fork(&tip).expect("original tip");
    assert_eq!(
        tree.restore_session().expect("original answer").messages,
        before
    );
}

#[test]
fn stop_denies_permission_and_keeps_same_session_mutations_blocked() {
    let project = Project::new();
    let mut app = app(&project);
    let tx = task(&mut app, &project.0, "seed");
    let before = app.session_tree.clone();
    let (reply, decision) = mpsc::channel();
    tx.send(UiEvent::PermissionRequest {
        request: runtime::PermissionRequest {
            tool_name: "bash".into(),
            input: "{}".into(),
            current_mode: PermissionMode::WorkspaceWrite,
            required_mode: PermissionMode::DangerFullAccess,
        },
        reply,
    })
    .expect("request");
    app.poll_worker(&egui::Context::default());
    assert!(app.pending_permission.is_some());
    app.stop_active_turn();
    assert!(matches!(
        decision.try_recv().expect("permission resolved"),
        runtime::PermissionPromptDecision::Deny { .. }
    ));
    assert!(app.running);
    app.begin_edit_message(1);
    app.begin_rename_session("seed");
    app.delete_session("seed");
    assert_eq!(app.editing_message, None);
    assert_eq!(app.pending_rename_session.as_deref(), Some("seed"));
    app.rename_buffer = "运行中的新标题".into();
    app.save_rename_session();
    assert_eq!(
        app.turns.values().next().unwrap().session_title,
        "运行中的新标题"
    );
    assert_eq!(
        runtime::load_session_state(&project.0, "seed")
            .unwrap()
            .0
            .title(),
        "运行中的新标题"
    );
    assert_eq!(app.session_tree, before);
    assert_eq!(app.turns.len(), 1);
}

#[test]
fn failed_rename_keeps_canonical_metadata_visible_and_retries_on_exit() {
    let project = Project::new();
    let mut app = app(&project);
    let before = app.session.as_ref().expect("session").messages.clone();
    app.begin_rename_session("seed");
    app.rename_buffer = "unsaved title".into();
    let export = runtime::sessions_dir(&project.0).join("seed.json");
    std::fs::remove_file(&export).expect("remove export");
    std::fs::create_dir(&export).expect("block export");
    app.save_rename_session();
    assert!(app.rename_error.is_some());
    assert_eq!(app.pending_rename_session.as_deref(), Some("seed"));
    assert_eq!(
        app.session.as_ref().expect("memory").title(),
        "unsaved title"
    );
    assert_eq!(app.sessions[0].title, "unsaved title");
    app.cancel_rename_session();
    app.select_session("seed");
    assert_eq!(app.session.as_ref().expect("memory").messages, before);
    std::fs::remove_dir(&export).expect("fix path");
    app.request_exit();
    assert!(app.try_finish_exit().expect("retry metadata save"));
    assert_eq!(
        runtime::load_session_state(&project.0, "seed")
            .expect("saved title")
            .0
            .title(),
        "unsaved title"
    );
}

#[test]
fn successful_worker_save_supersedes_older_failed_gui_state() {
    let project = Project::new();
    let mut app = app(&project);
    app.session_cache.remember_failure(
        &project.0,
        "seed",
        app.session_tree.clone().expect("old tree"),
    );
    let tx = task(&mut app, &project.0, "seed");
    let mut tree = completed(app.session_tree.clone().expect("tree"));
    runtime::save_session_state(&project.0, "seed", &mut tree).expect("worker save");
    tx.send(UiEvent::SessionFinished {
        tree: Some(tree.clone()),
        error: Some("cancelled".into()),
        save_error: None,
    })
    .expect("finish");
    app.poll_worker(&egui::Context::default());
    app.select_session("seed");
    assert_eq!(app.session_tree, Some(tree.clone()));
    app.request_exit();
    assert!(app.try_finish_exit().expect("no stale pending write"));
    assert_eq!(
        runtime::load_session_state(&project.0, "seed")
            .expect("worker state not overwritten")
            .1,
        tree
    );
}

#[test]
fn pending_tree_without_any_disk_file_is_listed_and_selectable() {
    let project = Project::new();
    let mut app = app(&project);
    let tree = completed(branched().0);
    app.session_cache
        .remember_failure(&project.0, "never-saved", tree.clone());
    app.reload_sessions();
    assert!(app
        .sessions
        .iter()
        .any(|summary| summary.id == "never-saved" && summary.message_count == 6));
    app.select_session("never-saved");
    assert_eq!(app.session_tree, Some(tree));
}

#[test]
fn invalid_context_edit_is_atomic_in_gui_state_and_on_disk() {
    let project = Project::new();
    let mut app = app(&project);
    let before = app.session.clone();
    let tree = app.session_tree.clone();
    let unfinished = vec![ConversationMessage::assistant(vec![
        ContentBlock::ToolUse {
            id: "unfinished".into(),
            name: "echo".into(),
            input: "{}".into(),
        },
    ])];
    assert!(app.replace_messages(unfinished).is_err());
    assert_eq!(app.session, before);
    assert_eq!(app.session_tree, tree);
    assert_eq!(
        Some(
            runtime::load_session_state(&project.0, "seed")
                .expect("disk unchanged")
                .1
        ),
        tree
    );
}

#[test]
fn disconnected_worker_never_fabricates_display_history() {
    let project = Project::new();
    let mut app = app(&project);
    let before = app.session_tree.clone();
    drop(task(&mut app, &project.0, "seed"));
    app.request_exit();
    app.poll_worker(&egui::Context::default());
    assert!(!app.exit_pending);
    assert_eq!(app.turns.len(), 0);
    assert_eq!(app.session_tree, before);
    assert!(app
        .error
        .as_deref()
        .expect("diagnostic")
        .contains("未取得最终 Runtime 状态"));
}
