use super::*;
use crate::app::batch_ui::ReceiptState;
use crate::worker::InputKind;

#[test]
fn skill_diagnostics_are_bounded_noncanonical_and_retained_after_finish() {
    let project = Project::new();
    let mut app = app(&project);
    let tx = task(&mut app, &project.0, "seed");
    let before = app.session_tree.clone();
    let diagnostic = runtime::ResourceDiagnostic {
        code: runtime::ResourceDiagnosticCode::TrustRequired,
        path: project.0.join(".toy/skills/review.md"),
        origin: Some(runtime::ResourceOrigin::Project),
    };
    tx.send(UiEvent::SkillDiagnostics(vec![diagnostic; 1024]))
        .unwrap();
    app.poll_worker(&egui::Context::default());
    assert_eq!(app.current_skill_diagnostics().unwrap().len(), 512);
    assert_eq!(app.session_tree, before);
    assert!(app.error.is_none());
    tx.send(UiEvent::SessionFinished {
        tree: before.clone(),
        error: None,
        save_error: None,
    })
    .unwrap();
    app.poll_worker(&egui::Context::default());
    assert_eq!(app.current_skill_diagnostics().unwrap().len(), 512);
    assert_eq!(app.session_tree, before);
    assert_eq!(app.turns.len(), 0);
}
#[test]
fn skill_diagnostics_never_leak_between_projects_with_same_session_id() {
    let first = Project::new();
    let second = Project::new();
    let mut app = app(&first);
    let tx = task(&mut app, &second.0, "seed");
    tx.send(UiEvent::SkillDiagnostics(vec![
        runtime::ResourceDiagnostic {
            code: runtime::ResourceDiagnosticCode::Indexed,
            path: second.0.join(".toy/skills/review.md"),
            origin: Some(runtime::ResourceOrigin::Project),
        },
    ]))
    .unwrap();
    app.poll_worker(&egui::Context::default());
    assert!(app.current_skill_diagnostics().is_none());
    app.project_root = Some(second.0.clone());
    assert_eq!(app.current_skill_diagnostics().unwrap().len(), 1);
    tx.send(UiEvent::SkillDiagnostics(vec![])).unwrap();
    app.poll_worker(&egui::Context::default());
    assert_eq!(app.current_skill_diagnostics().unwrap().len(), 0);
    app.project_root = Some(first.0.clone());
    assert!(app.current_skill_diagnostics().is_none());
}

#[test]
fn running_composer_queues_only_to_selected_project_session_without_fabricating_history() {
    let first = Project::new();
    let second = Project::new();
    let mut app = app(&first);
    let _first_tx = task(&mut app, &first.0, "seed");
    let _second_tx = task(&mut app, &second.0, "seed");
    let before = app.session_tree.clone();
    app.input = "steer first".into();
    app.send_message();
    assert_eq!(app.input, "");
    assert_eq!(app.session_tree, before);
    assert_eq!(
        app.turns[&(first.0.clone(), "seed".into())].receipts.len(),
        1
    );
    assert!(app.turns[&(second.0.clone(), "seed".into())]
        .receipts
        .is_empty());
    assert!(matches!(
        app.current_receipts()[0].state,
        ReceiptState::Pending
    ));
    for i in 1..64 {
        app.input = format!("input {i}");
        app.queue_message();
    }
    app.input = "retain rejected text".into();
    app.queue_message();
    assert_eq!(app.input, "retain rejected text");
    assert!(app.error.as_deref().unwrap().contains("队列已满"));
    assert_eq!(app.current_receipts().len(), 64);
}

#[test]
fn cancel_preserves_queue_stop_discards_it_and_late_inputs_remain_in_composer() {
    let project = Project::new();
    let mut app = app(&project);
    let _tx = task(&mut app, &project.0, "seed");
    app.input_kind = InputKind::FollowUp;
    app.input = "follow".into();
    app.send_message();
    app.cancel_active_turn();
    assert!(matches!(
        app.current_receipts()[0].state,
        ReceiptState::Pending
    ));
    assert!(app.current_turn().unwrap().cancel.load(Ordering::Acquire));
    app.stop_active_turn();
    assert!(matches!(
        app.current_receipts()[0].state,
        ReceiptState::Discarded(_)
    ));
    app.input = "not accepted".into();
    app.send_message();
    assert_eq!(app.input, "not accepted");
    assert!(app.running);
    assert_eq!(app.turns.len(), 1);
}

#[test]
fn recorded_is_not_saved_and_owner_checkpoint_installs_only_canonical_tree() {
    let project = Project::new();
    let mut app = app(&project);
    let tx = task(&mut app, &project.0, "seed");
    let before = app.session_tree.clone();
    app.input = "queue-only preview".into();
    app.send_message();
    tx.send(UiEvent::InputRecorded { id: 1, owner: 0 }).unwrap();
    app.poll_worker(&egui::Context::default());
    assert!(matches!(
        app.current_receipts()[0].state,
        ReceiptState::Recorded(0)
    ));
    assert_eq!(app.session_tree, before);
    let mut tree = completed(before.unwrap());
    runtime::save_session_state(&project.0, "seed", &mut tree).unwrap();
    tx.send(UiEvent::OwnerFinished {
        id: 0,
        incorporated: vec![1],
        tree: Some(tree.clone()),
        error: None,
        save_error: None,
    })
    .unwrap();
    app.poll_worker(&egui::Context::default());
    assert_eq!(app.session_tree, Some(tree.clone()));
    assert!(matches!(
        app.current_receipts()[0].state,
        ReceiptState::Finished {
            owner: 0,
            error: None
        }
    ));
    let turn = app.current_turn().unwrap();
    assert!(turn.pending_user.is_none());
    assert_eq!(turn.stream_text, "");
    assert!(turn.live_tools.is_empty());
    assert!(app.running, "checkpoint is not SessionFinished");
    tx.send(UiEvent::SessionFinished {
        tree: Some(tree),
        error: None,
        save_error: None,
    })
    .unwrap();
    app.poll_worker(&egui::Context::default());
    assert!(!app.running);
    assert_eq!(app.current_receipts().len(), 1);
    assert!(app.current_receipts()[0]
        .state
        .label(1)
        .contains("无独立回答"));
}

#[test]
fn disconnected_worker_marks_unconfirmed_receipts_unknown_instead_of_retrying() {
    let project = Project::new();
    let mut app = app(&project);
    let tx = task(&mut app, &project.0, "seed");
    let before = app.session_tree.clone();
    app.input = "accepted but unconfirmed".into();
    app.send_message();
    drop(tx);
    app.poll_worker(&egui::Context::default());
    assert_eq!(app.session_tree, before);
    assert!(matches!(
        app.current_receipts()[0].state,
        ReceiptState::Unknown
    ));
    assert!(app.current_receipts()[0]
        .state
        .label(1)
        .contains("不要盲目重试"));
}

#[test]
fn receipt_projection_is_bounded_and_never_overwrites_canonical_state() {
    let project = Project::new();
    let mut app = app(&project);
    let _tx = task(&mut app, &project.0, "seed");
    let before = app.session_tree.clone();
    app.turns
        .get_mut(&(project.0.clone(), "seed".into()))
        .unwrap()
        .receipts = (1000..1128)
        .map(|id| InputReceipt {
            id,
            preview: "retired receipt".into(),
            kind: InputKind::Steering,
            state: ReceiptState::Finished {
                owner: 0,
                error: None,
            },
        })
        .collect();
    for id in 1..=64 {
        app.input = format!("queued {id}");
        app.queue_message();
    }
    assert_eq!(app.current_receipts().len(), 128);
    assert_eq!(app.session_tree, before);
    assert_eq!(
        app.current_receipts()
            .iter()
            .filter(|receipt| matches!(receipt.state, ReceiptState::Pending))
            .count(),
        64
    );
    app.input = "overflow".into();
    app.queue_message();
    assert_eq!(app.input, "overflow");
    assert_eq!(app.current_receipts().len(), 128);
}

fn permission(tx: &Sender<UiEvent>) -> mpsc::Receiver<runtime::PermissionPromptDecision> {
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
    .unwrap();
    decision
}

#[test]
fn composer_text_never_answers_a_permission_request() {
    let project = Project::new();
    let mut app = app(&project);
    let tx = task(&mut app, &project.0, "seed");
    let decision = permission(&tx);
    app.poll_worker(&egui::Context::default());
    app.input = "yes".into();
    app.send_message();
    assert!(app.pending_permission.is_some());
    assert!(matches!(
        decision.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    assert_eq!(app.current_receipts().len(), 1);
    app.resolve_permission(runtime::PermissionPromptDecision::Deny {
        reason: "explicit approval channel".into(),
    });
    assert!(matches!(
        decision.try_recv().unwrap(),
        runtime::PermissionPromptDecision::Deny { .. }
    ));
}

#[test]
fn concurrent_permission_requests_are_serialized_and_stop_exit_deny_the_correct_channels() {
    let first = Project::new();
    let second = Project::new();
    let mut app = app(&first);
    let first_tx = task(&mut app, &first.0, "seed");
    let second_tx = task(&mut app, &second.0, "seed");
    let first_decision = permission(&first_tx);
    app.poll_worker(&egui::Context::default());
    let second_decision = permission(&second_tx);
    app.poll_worker(&egui::Context::default());
    assert_eq!(app.pending_permission.as_ref().unwrap().key.0, first.0);
    assert_eq!(app.permission_queue.len(), 1);
    app.stop_active_turn();
    assert!(matches!(
        first_decision.try_recv().unwrap(),
        runtime::PermissionPromptDecision::Deny { .. }
    ));
    assert_eq!(app.pending_permission.as_ref().unwrap().key.0, second.0);
    assert!(matches!(
        second_decision.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    app.request_exit();
    assert!(matches!(
        second_decision.try_recv().unwrap(),
        runtime::PermissionPromptDecision::Deny { .. }
    ));
    assert!(app.permission_queue.is_empty());
    assert!(app.pending_permission.is_none());
    assert_eq!(app.turns.len(), 2);
}
