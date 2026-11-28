use super::super::control::{Accepted, Controller, InputKind};
use super::super::Work;
use super::{exit, submit, InputOwnerGuard, LineResult};
use runtime::PermissionPromptDecision;
use std::io::{self, Write};
use std::sync::atomic::Ordering;
use std::sync::mpsc;

#[test]
fn reader_dispatches_one_root_then_explicit_steering_and_default_follow_up() {
    let control = Controller::new();
    let (tx, rx) = mpsc::channel();
    let mut out = Vec::new();
    assert!(matches!(
        submit(&control, &tx, "root", &mut out).unwrap(),
        LineResult::Accepted
    ));
    assert!(matches!(rx.try_recv().unwrap(),Work::Turn(input)if input.text=="root"));
    submit(&control, &tx, "follow", &mut out).unwrap();
    submit(&control, &tx, "/steer steering", &mut out).unwrap();
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
    assert_eq!(control.poll().unwrap().unwrap().text, "steering");
    assert_eq!(control.advance().unwrap().unwrap().text, "follow");
}
#[test]
fn pending_approval_rejects_bare_yes_and_requires_explicit_typed_input_or_matching_id() {
    let control = Controller::new();
    let (tx, rx) = mpsc::channel();
    let mut out = Vec::new();
    submit(&control, &tx, "root", &mut out).unwrap();
    rx.try_recv().unwrap();
    let (id, reply) = control.register_approval().unwrap();
    assert!(submit(&control, &tx, "yes", &mut out).is_err());
    assert!(matches!(reply.try_recv(), Err(mpsc::TryRecvError::Empty)));
    assert!(control.poll().unwrap().is_none());
    submit(&control, &tx, "/follow-up yes", &mut out).unwrap();
    assert!(control.poll().unwrap().is_none());
    assert!(submit(&control, &tx, &format!("/approve {}", id + 1), &mut out).is_err());
    submit(&control, &tx, &format!("/deny {id}"), &mut out).unwrap();
    assert!(matches!(
        reply.try_recv().unwrap(),
        PermissionPromptDecision::Deny { .. }
    ));
    assert!(submit(&control, &tx, &format!("/approve {id}"), &mut out).is_err());
}
#[test]
fn old_commands_are_idle_only_and_are_never_injected_as_user_messages() {
    let control = Controller::new();
    let (tx, rx) = mpsc::channel();
    let mut out = Vec::new();
    submit(&control, &tx, "/status", &mut out).unwrap();
    assert!(matches!(rx.try_recv().unwrap(), Work::Command(_)));
    assert!(submit(&control, &tx, "not a command follow-up", &mut out).is_err());
    control.finish_work().unwrap();
    submit(&control, &tx, "root", &mut out).unwrap();
    rx.try_recv().unwrap();
    assert!(submit(&control, &tx, "/session switch other", &mut out).is_err());
    assert!(submit(&control, &tx, "/model unsafe-change", &mut out).is_err());
    assert!(control.poll().unwrap().is_none());
    assert!(matches!(
        submit(&control, &tx, "/help", &mut out).unwrap(),
        LineResult::Handled
    ));
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
}
#[test]
fn invalid_control_arguments_do_not_turn_into_prompts_or_execute_commands() {
    let control = Controller::new();
    let (tx, rx) = mpsc::channel();
    let mut out = Vec::new();
    for line in [
        "/steer",
        "/follow-up",
        "/approve",
        "/deny 1 extra",
        "/cancel extra",
        "/stop extra",
        "/queue extra",
        "/exit extra",
        "/quit extra",
    ] {
        assert!(submit(&control, &tx, line, &mut out).is_err(), "{line}");
    }
    assert!(!control.is_busy().unwrap());
    assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
}
#[test]
fn eof_preserves_queue_but_explicit_exit_discards_it_and_revokes_pending_approval() {
    for drain in [true, false] {
        let control = Controller::new();
        let (tx, rx) = mpsc::channel();
        let mut out = Vec::new();
        let Accepted::Root(_) = control.accept("root".into(), None).unwrap() else {
            panic!("root")
        };
        control
            .accept("next".into(), Some(InputKind::FollowUp))
            .unwrap();
        let (_, reply) = control.register_approval().unwrap();
        let token = control.token().unwrap();
        exit(&control, &tx, drain, &mut out).unwrap();
        assert!(matches!(rx.try_recv().unwrap(), Work::Exit));
        assert_eq!(token.load(Ordering::Acquire), !drain);
        assert!(matches!(
            reply.try_recv().unwrap(),
            PermissionPromptDecision::Deny { .. }
        ));
        assert_eq!(control.advance().unwrap().is_some(), drain);
    }
}
struct Broken;
impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("broken terminal"))
    }
    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::other("broken terminal"))
    }
}
#[test]
fn failed_exit_receipt_output_still_notifies_host_and_does_not_leave_reader_waiting() {
    let control = Controller::new();
    control.accept("root".into(), None).unwrap();
    control.accept("never".into(), None).unwrap();
    let (tx, rx) = mpsc::channel();
    assert!(matches!(
        submit(&control, &tx, "/exit", &mut Broken).unwrap(),
        LineResult::Exit
    ));
    assert!(matches!(rx.try_recv().unwrap(), Work::Exit));
    assert!(control.advance().unwrap().is_none());
}
#[test]
fn abnormal_input_owner_drop_fails_closed_without_replaying_accepted_work() {
    let control = Controller::new();
    control.accept("root".into(), None).unwrap();
    control.accept("never".into(), None).unwrap();
    let token = control.token().unwrap();
    drop(InputOwnerGuard {
        control: control.clone(),
        normal: false,
    });
    assert!(token.load(Ordering::Acquire));
    assert!(control.advance().unwrap().is_none());
    assert!(control.accept("later".into(), None).is_err());
}
