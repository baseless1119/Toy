use super::{Controller, ReplPrompter};
use runtime::{
    PermissionMode, PermissionPromptDecision, PermissionPrompter, PermissionRequest, RunContext,
};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn request() -> PermissionRequest {
    PermissionRequest {
        tool_name: "bash".into(),
        input: "echo never".into(),
        current_mode: PermissionMode::WorkspaceWrite,
        required_mode: PermissionMode::DangerFullAccess,
    }
}
#[test]
fn context_cancellation_revokes_approval_even_if_reply_channel_is_kept_open() {
    let control = Controller::new();
    control.accept("root".into(), None).unwrap();
    let context = RunContext::detached().with_cancellation(control.token().unwrap());
    let worker_context = context.clone();
    let worker_control = control.clone();
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let decision = ReplPrompter::new(worker_control, worker_context).decide(&request());
        tx.send(decision).unwrap();
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let (id, held) = loop {
        if let Some(pending) = &control.0.lock().unwrap().approval {
            break (pending.id, pending.reply.clone());
        }
        assert!(Instant::now() < deadline, "approval registration deadline");
        std::thread::sleep(Duration::from_millis(1));
    };
    context.cancel();
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(10)).unwrap(),
        PermissionPromptDecision::Deny { .. }
    ));
    worker.join().unwrap();
    assert!(held.send(PermissionPromptDecision::Allow).is_err());
    assert!(control.answer_approval(id, true).is_err());
    assert!(control.0.lock().unwrap().approval.is_none());
}
#[test]
fn already_expired_context_never_registers_an_approval_or_waits_for_input() {
    let control = Controller::new();
    control.accept("root".into(), None).unwrap();
    let context = RunContext::detached()
        .with_cancellation(control.token().unwrap())
        .with_deadline(Instant::now());
    assert!(matches!(
        ReplPrompter::new(control.clone(), context).decide(&request()),
        PermissionPromptDecision::Deny { .. }
    ));
    let state = control.0.lock().unwrap();
    assert!(state.approval.is_none());
    assert_eq!(state.next_approval, 1);
}
