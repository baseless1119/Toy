use super::{Accepted, Controller, Input, InputKind, CAPACITY};
use runtime::PermissionPromptDecision;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};

fn root(control: &Controller) -> Input {
    let Accepted::Root(input) = control.accept("root".into(), None).unwrap() else {
        panic!("root")
    };
    input
}
fn queue(control: &Controller, kind: InputKind) -> u64 {
    let Accepted::Queued { id, .. } = control.accept("queued".into(), Some(kind)).unwrap() else {
        panic!("queue")
    };
    id
}

#[test]
fn transferred_inputs_retain_capacity_until_frozen_group_is_published_and_advanced() {
    let control = Controller::new();
    root(&control);
    for _ in 0..CAPACITY {
        queue(&control, InputKind::Steering);
    }
    assert!(control.accept("overflow".into(), None).is_err());
    assert!(control.poll().unwrap().is_some());
    assert!(control.accept("still full".into(), None).is_err());
    assert_eq!(control.freeze(None, None).unwrap(), None);
    control.advance().unwrap().unwrap();
    queue(&control, InputKind::FollowUp);
    queue(&control, InputKind::FollowUp);
    assert!(control.accept("full again".into(), None).is_err());
}
#[test]
fn cancel_preserves_queue_and_fresh_token_while_stop_discards_only_unconsumed() {
    let control = Controller::new();
    root(&control);
    let follow = queue(&control, InputKind::FollowUp);
    let steer = queue(&control, InputKind::Steering);
    assert_eq!(control.poll().unwrap().unwrap().id, steer);
    let old = control.token().unwrap();
    control.cancel().unwrap();
    assert!(old.load(Ordering::Acquire));
    assert!(control.freeze(None, None).unwrap().is_some());
    assert_eq!(control.advance().unwrap().unwrap().id, follow);
    let fresh = control.token().unwrap();
    assert!(!fresh.load(Ordering::Acquire));
    assert!(!Arc::ptr_eq(&old, &fresh));
    let pending = queue(&control, InputKind::Steering);
    assert_eq!(control.stop().unwrap(), [pending]);
    assert!(fresh.load(Ordering::Acquire));
    assert!(control.accept("late".into(), None).is_err());
    assert!(control.advance().unwrap().is_none());
    control.finish_work().unwrap();
    assert!(matches!(
        control.accept("next batch".into(), None).unwrap(),
        Accepted::Root(_)
    ));
}
#[test]
fn save_failure_wins_and_late_cancel_cannot_rewrite_a_frozen_success_group() {
    let control = Controller::new();
    root(&control);
    let frozen = control.freeze(None, None).unwrap();
    control.cancel().unwrap();
    assert_eq!(frozen, None);
    assert_eq!(
        control
            .freeze(Some("provider".into()), Some("disk"))
            .unwrap(),
        Some("disk".into())
    );
    assert!(control.advance().unwrap().is_none());
    assert!(control.accept("finishing".into(), None).is_err());
}
#[test]
fn approval_ids_are_unique_stale_replies_fail_and_plain_text_is_not_approval_or_steering() {
    let control = Controller::new();
    root(&control);
    queue(&control, InputKind::FollowUp);
    let (first, rx) = control.register_approval().unwrap();
    assert!(control.accept("yes".into(), None).is_err());
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    queue(&control, InputKind::Steering);
    control.cancel().unwrap();
    assert!(matches!(
        rx.try_recv().unwrap(),
        PermissionPromptDecision::Deny { .. }
    ));
    control.advance().unwrap().unwrap();
    let (second, rx) = control.register_approval().unwrap();
    assert!(second > first);
    assert!(control.answer_approval(first, true).is_err());
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    control.answer_approval(second, true).unwrap();
    assert!(matches!(
        rx.try_recv().unwrap(),
        PermissionPromptDecision::Allow
    ));
    assert!(control.answer_approval(second, true).is_err());
    let (_, rx) = control.register_approval().unwrap();
    control.finish_work().unwrap();
    assert!(matches!(
        rx.try_recv().unwrap(),
        PermissionPromptDecision::Deny { .. }
    ));
}
#[test]
fn eof_drains_accepted_inputs_without_cancelling_tokens_but_denies_all_approvals() {
    let control = Controller::new();
    root(&control);
    let follow = queue(&control, InputKind::FollowUp);
    let steer = queue(&control, InputKind::Steering);
    let (_, rx) = control.register_approval().unwrap();
    let token = control.token().unwrap();
    assert_eq!(control.close_input(true).unwrap(), [] as [u64; 0]);
    assert!(!token.load(Ordering::Acquire));
    assert!(matches!(
        rx.try_recv().unwrap(),
        PermissionPromptDecision::Deny { .. }
    ));
    assert_eq!(control.poll().unwrap().unwrap().id, steer);
    assert_eq!(control.advance().unwrap().unwrap().id, follow);
    assert!(!control.token().unwrap().load(Ordering::Acquire));
    assert!(control.register_approval().is_err());
    assert!(control.accept("after EOF".into(), None).is_err());
    control.finish_work().unwrap();
    assert!(control.accept("still closed".into(), None).is_err());
}
#[test]
fn counter_exhaustion_rejects_without_accepting_an_input_or_registering_an_approval() {
    let control = Controller::new();
    control.0.lock().unwrap().next_input = u64::MAX;
    assert!(control.accept("exhausted".into(), None).is_err());
    assert!(!control.is_busy().unwrap());
    control.0.lock().unwrap().next_input = 1;
    root(&control);
    control.0.lock().unwrap().next_approval = u64::MAX;
    assert!(control.register_approval().is_err());
    assert!(control.0.lock().unwrap().approval.is_none());
}

#[test]
fn poison_after_transfer_still_saves_complete_canonical_and_never_runs_pending_input() {
    use super::super::batch::run_batch;
    use super::super::test_support::{answer, conversation, saved, Project};
    let project = Project::new();
    let control = Controller::new();
    let first = root(&control);
    let steer = queue(&control, InputKind::Steering);
    let follow = queue(&control, InputKind::FollowUp);
    let mut calls = 0;
    let mut runtime = conversation(|_, _| {
        calls += 1;
        assert!(calls <= 2, "pending input must not replay");
        if calls == 2 {
            let broken = control.clone();
            assert!(std::thread::spawn(move || {
                let _guard = broken.0.lock().unwrap();
                panic!("poison after transfer");
            })
            .join()
            .is_err());
        }
        Ok(answer("answer"))
    });
    let mut bytes = Vec::new();
    let report = run_batch(
        &mut runtime,
        &project.request(),
        first,
        &control,
        &mut bytes,
    );
    assert_eq!(runtime.session().messages.len(), 4);
    assert!(report.fatal_error.is_some());
    assert!(report.save_error.is_none());
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains(&format!(
        "incorporated=[{steer}] status=error: REPL input lock poisoned"
    )));
    assert!(!text.contains(&format!("[owner {follow} started]")));
    assert_eq!(text.matches("[settled]").count(), 1);
    saved(&runtime, &project);
}

#[test]
fn commands_and_roots_cannot_overlap_or_mutate_the_selected_session_while_busy() {
    let control = Controller::new();
    control.begin_command().unwrap();
    assert!(control
        .accept("not queued into command".into(), Some(InputKind::Steering))
        .is_err());
    assert!(control.begin_command().is_err());
    control.finish_work().unwrap();
    root(&control);
    assert!(control.begin_command().is_err());
}
#[test]
fn poisoned_control_fails_closed_and_cancels_the_current_owner() {
    let control = Controller::new();
    root(&control);
    let token = control.token().unwrap();
    let broken = control.clone();
    assert!(std::thread::spawn(move || {
        let _guard = broken.0.lock().unwrap();
        panic!("poison");
    })
    .join()
    .is_err());
    assert!(control.poll().is_err());
    assert!(token.load(Ordering::Acquire));
    assert!(control.accept("no replay".into(), None).is_err());
}
