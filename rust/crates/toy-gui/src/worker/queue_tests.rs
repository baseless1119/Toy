use super::*;

#[path = "queue_failure_tests.rs"]
mod failures;

fn control() -> TurnControl {
    TurnControl::new(Arc::new(AtomicBool::new(false)))
}

#[test]
fn transfer_keeps_capacity_until_retirement_and_follow_up_is_never_polled() {
    let control = control();
    let follow = control
        .enqueue("follow".into(), InputKind::FollowUp)
        .unwrap();
    for i in 0..CAPACITY - 1 {
        control
            .enqueue(format!("steer-{i}"), InputKind::Steering)
            .unwrap();
    }
    for i in 0..CAPACITY - 1 {
        assert_eq!(control.poll().unwrap(), Some(format!("steer-{i}")));
    }
    assert_eq!(control.poll().unwrap(), None);
    assert_eq!(control.recorded().unwrap().len(), CAPACITY - 1);
    assert!(control
        .enqueue("overflow".into(), InputKind::Steering)
        .is_err());
    assert_eq!(control.advance().unwrap().unwrap().id, follow);
    assert!(control
        .enqueue("capacity released".into(), InputKind::Steering)
        .is_ok());
}

#[test]
fn cancel_keeps_queue_fresh_token_and_interrupt_discards_only_unconsumed() {
    let control = control();
    let old = control.token().unwrap();
    let transferred = control
        .enqueue("taken".into(), InputKind::Steering)
        .unwrap();
    control.poll().unwrap();
    let next = control.enqueue("next".into(), InputKind::FollowUp).unwrap();
    control.cancel().unwrap();
    assert!(old.load(Ordering::Acquire));
    assert_eq!(control.recorded().unwrap(), [transferred]);
    assert!(control.freeze(None, None).unwrap().is_some());
    assert_eq!(control.advance().unwrap().unwrap().id, next);
    let fresh = control.token().unwrap();
    assert!(!Arc::ptr_eq(&old, &fresh));
    assert!(!fresh.load(Ordering::Acquire));
    let discarded = control.enqueue("drop".into(), InputKind::Steering).unwrap();
    assert_eq!(control.interrupt().unwrap(), [discarded]);
    assert!(control
        .enqueue("rejected".into(), InputKind::Steering)
        .is_err());
    assert!(control.advance().unwrap().is_none());
}

#[test]
fn frozen_outcome_is_not_reinterpreted_by_later_cancel_and_save_error_wins() {
    let control = control();
    let frozen = control.freeze(None, None).unwrap();
    control.cancel().unwrap();
    assert_eq!(frozen, None);
    assert_eq!(
        control
            .freeze(Some("provider".into()), Some("save"))
            .unwrap()
            .as_deref(),
        Some("save")
    );
}

#[test]
fn finishing_steering_remains_an_independent_owner_and_close_rejects_late_acceptance() {
    let control = control();
    assert_eq!(control.poll().unwrap(), None);
    let frozen = control.freeze(None, None).unwrap();
    let late = control.enqueue("late".into(), InputKind::Steering).unwrap();
    assert_eq!(frozen, None);
    assert_eq!(control.advance().unwrap().unwrap().id, late);
    assert!(control.advance().unwrap().is_none());
    assert!(control
        .enqueue("after close".into(), InputKind::Steering)
        .is_err());
}

#[test]
fn interrupt_after_freeze_preserves_the_frozen_group_and_drops_only_pending() {
    let control = control();
    let taken = control
        .enqueue("taken".into(), InputKind::Steering)
        .unwrap();
    control.poll().unwrap();
    let pending = control
        .enqueue("pending".into(), InputKind::FollowUp)
        .unwrap();
    let recorded = control.recorded().unwrap();
    let frozen = control.freeze(None, None).unwrap();
    assert_eq!(control.interrupt().unwrap(), [pending]);
    assert_eq!(control.recorded().unwrap(), [taken]);
    assert_eq!(recorded, [taken]);
    assert_eq!(frozen, None);
    assert!(control.advance().unwrap().is_none());
}

#[test]
fn poisoned_queue_fails_closed_and_cancels_the_current_owner() {
    let control = control();
    let token = control.token().unwrap();
    let other = control.clone();
    assert!(std::thread::spawn(move || {
        let _lock = other.0.lock().unwrap();
        panic!("fixture poison");
    })
    .join()
    .is_err());
    assert_eq!(control.poll().unwrap_err(), "GUI input lock poisoned");
    assert!(token.load(Ordering::Acquire));
    assert!(control
        .enqueue("rejected".into(), InputKind::FollowUp)
        .is_err());
}
