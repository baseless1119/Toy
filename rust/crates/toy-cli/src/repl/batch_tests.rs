use super::super::control::{Controller, InputKind};
use super::super::test_support::{
    answer, conversation, output, queue, root, saved, users, Project,
};
use super::run_batch;
use runtime::{AssistantEvent, ContentBlock, RuntimeError};
use std::io::{self, Write};
use std::sync::atomic::Ordering;

#[test]
fn fifo_single_iteration_injection_then_follow_up_with_one_settlement() {
    let project = Project::new();
    let control = Controller::new();
    let first = root(&control);
    let s1 = queue(&control, "s1", InputKind::Steering);
    let s2 = queue(&control, "s2", InputKind::Steering);
    let follow = queue(&control, "follow", InputKind::FollowUp);
    let mut call = 0;
    let mut runtime = conversation(|request, _| {
        call += 1;
        let expected = match call {
            1 => vec!["root"],
            2 => vec!["root", "s1"],
            3 => vec!["root", "s1", "s2"],
            4 => vec!["root", "s1", "s2", "follow"],
            _ => panic!("extra provider call"),
        };
        assert_eq!(users(&request), expected);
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
    assert!(report.save_error.is_none() && report.fatal_error.is_none());
    let text = output(bytes);
    assert!(text.contains(&format!("[recorded {s1} owner=1; not saved]")));
    assert!(text.contains(&format!("[recorded {s2} owner=1; not saved]")));
    assert!(text.contains(&format!(
        "[finished owner=1 incorporated=[{s1}, {s2}] status=ok]"
    )));
    assert!(text.contains(&format!("[owner {follow} started]")));
    assert_eq!(text.matches(" started]").count(), 2);
    assert_eq!(text.matches("[settled]").count(), 1);
    saved(&runtime, &project);
}
#[test]
fn steering_into_follow_up_uses_current_owner_not_batch_root() {
    let project = Project::new();
    let control = Controller::new();
    let first = root(&control);
    let follow = queue(&control, "follow", InputKind::FollowUp);
    let steer = std::cell::Cell::new(0);
    let mut call = 0;
    let mut runtime = conversation(|request, _| {
        call += 1;
        match call {
            1 => assert_eq!(users(&request), ["root"]),
            2 => {
                assert_eq!(users(&request), ["root", "follow"]);
                steer.set(queue(&control, "inside", InputKind::Steering));
            }
            3 => assert_eq!(users(&request), ["root", "follow", "inside"]),
            _ => panic!("replay"),
        }
        Ok(answer("answer"))
    });
    let mut bytes = Vec::new();
    run_batch(
        &mut runtime,
        &project.request(),
        first,
        &control,
        &mut bytes,
    );
    let text = output(bytes);
    let steer = steer.get();
    assert!(text.contains(&format!("[recorded {steer} owner={follow}; not saved]")));
    assert!(!text.contains(&format!("[recorded {steer} owner=1;")));
    saved(&runtime, &project);
}
#[test]
fn cancellation_after_transfer_keeps_canonical_and_follow_up_has_fresh_context() {
    let project = Project::new();
    let control = Controller::new();
    let first = root(&control);
    let steer = queue(&control, "taken", InputKind::Steering);
    let follow = queue(&control, "follow", InputKind::FollowUp);
    let old = control.token().unwrap();
    let mut call = 0;
    let mut runtime = conversation(|request, context| {
        call += 1;
        match call {
            1 => {}
            2 => {
                assert_eq!(users(&request), ["root", "taken"]);
                control.cancel().unwrap();
                assert!(context.is_cancelled());
                return Err(RuntimeError::new("cancelled after transfer"));
            }
            3 => {
                assert!(old.load(Ordering::Acquire));
                assert!(!context.is_cancelled());
                assert_eq!(users(&request), ["root", "taken", "follow"]);
            }
            _ => panic!("replay"),
        }
        Ok(answer("answer"))
    });
    let mut bytes = Vec::new();
    run_batch(
        &mut runtime,
        &project.request(),
        first,
        &control,
        &mut bytes,
    );
    let text = output(bytes);
    assert!(text.contains(&format!(
        "[finished owner=1 incorporated=[{steer}] status=error:"
    )));
    assert!(text.contains(&format!(
        "[finished owner={follow} incorporated=[] status=ok]"
    )));
    saved(&runtime, &project);
}
#[test]
fn interrupt_drops_only_unconsumed_and_does_not_replay_recorded_input() {
    let project = Project::new();
    let control = Controller::new();
    let first = root(&control);
    let steer = queue(&control, "taken", InputKind::Steering);
    let pending = queue(&control, "never", InputKind::FollowUp);
    let mut call = 0;
    let mut runtime = conversation(|_, _| {
        call += 1;
        assert!(call <= 2);
        if call == 2 {
            assert_eq!(control.stop().unwrap(), [pending]);
            return Err(RuntimeError::new("stopped"));
        }
        Ok(answer("answer"))
    });
    let mut bytes = Vec::new();
    run_batch(
        &mut runtime,
        &project.request(),
        first,
        &control,
        &mut bytes,
    );
    let text = output(bytes);
    assert!(text.contains(&format!("incorporated=[{steer}] status=error:")));
    assert_eq!(text.matches(" started]").count(), 1);
    saved(&runtime, &project);
}
#[test]
fn budget_exhausted_unpolled_steering_runs_as_independent_fallback() {
    let project = Project::new();
    let control = Controller::new();
    let first = root(&control);
    let steer = queue(&control, "late", InputKind::Steering);
    let mut calls = 0;
    let mut runtime = conversation(|request, _| {
        calls += 1;
        assert!(calls <= 2);
        if calls == 2 {
            assert_eq!(users(&request), ["root", "late"]);
        }
        Ok(answer("answer"))
    })
    .with_max_iterations(1);
    let mut bytes = Vec::new();
    run_batch(
        &mut runtime,
        &project.request(),
        first,
        &control,
        &mut bytes,
    );
    let text = output(bytes);
    assert_eq!(text.matches(" started]").count(), 2);
    assert!(!text.contains("[recorded"));
    assert!(text.contains(&format!("[owner {steer} started]")));
    saved(&runtime, &project);
}
#[test]
fn provider_failure_retains_transferred_input_without_retry_or_false_answer() {
    let project = Project::new();
    let control = Controller::new();
    let first = root(&control);
    let steer = queue(&control, "taken", InputKind::Steering);
    let mut calls = 0;
    let mut runtime = conversation(|_, _| {
        calls += 1;
        assert!(calls <= 2);
        if calls == 2 {
            Err(RuntimeError::new("provider failed"))
        } else {
            Ok(answer("first"))
        }
    });
    let mut bytes = Vec::new();
    run_batch(
        &mut runtime,
        &project.request(),
        first,
        &control,
        &mut bytes,
    );
    assert_eq!(runtime.session().messages.len(), 3);
    assert!(output(bytes).contains(&format!(
        "incorporated=[{steer}] status=error: provider failed"
    )));
    saved(&runtime, &project);
}
#[test]
fn export_failure_is_frozen_but_next_owner_can_save_same_runtime_cumulative_history() {
    let project = Project::new();
    let request = project.request();
    std::fs::create_dir(&request.session_path).unwrap();
    let control = Controller::new();
    let first = root(&control);
    let follow = queue(&control, "follow", InputKind::FollowUp);
    let mut calls = 0;
    let mut runtime = conversation(|_, _| {
        calls += 1;
        assert!(calls <= 2);
        if calls == 2 {
            assert!(runtime::session_tree_path_for(&request.session_path)
                .unwrap()
                .is_file());
            std::fs::remove_dir(&request.session_path).unwrap();
        }
        Ok(answer("answer"))
    });
    let mut bytes = Vec::new();
    let report = run_batch(&mut runtime, &request, first, &control, &mut bytes);
    let text = output(bytes);
    assert!(report.save_error.is_none());
    assert!(text.contains("[finished owner=1 incorporated=[] status=error:"));
    assert!(text.contains(&format!(
        "[finished owner={follow} incorporated=[] status=ok]"
    )));
    saved(&runtime, &project);
}
struct FailRecorded {
    bytes: Vec<u8>,
    failed: bool,
}
impl Write for FailRecorded {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.failed {
            return Err(io::Error::other("receipt pipe lost"));
        }
        self.bytes.extend_from_slice(buf);
        if self.bytes.windows(9).any(|w| w == b"[recorded") {
            self.failed = true;
            return Err(io::Error::other("receipt pipe lost"));
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.failed {
            Err(io::Error::other("receipt pipe lost"))
        } else {
            Ok(())
        }
    }
}
#[test]
fn receipt_output_failure_still_saves_transfer_and_does_not_execute_pending_follow_up() {
    let project = Project::new();
    let control = Controller::new();
    let first = root(&control);
    queue(&control, "taken", InputKind::Steering);
    queue(&control, "never", InputKind::FollowUp);
    let mut calls = 0;
    let mut runtime = conversation(|_, _| {
        calls += 1;
        assert!(calls <= 2, "pending follow-up must not execute");
        Ok(answer("answer"))
    });
    let mut output = FailRecorded {
        bytes: vec![],
        failed: false,
    };
    let report = run_batch(
        &mut runtime,
        &project.request(),
        first,
        &control,
        &mut output,
    );
    assert!(report.fatal_error.is_some());
    assert!(report.save_error.is_none());
    assert_eq!(runtime.session().messages.len(), 4);
    assert!(control.accept("closed".into(), None).is_err());
    saved(&runtime, &project);
}
struct CancelOnFinished {
    control: Controller,
    on_finish: fn(&Controller),
    bytes: Vec<u8>,
    cancelled: bool,
}
impl Write for CancelOnFinished {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(buf);
        if !self.cancelled && self.bytes.windows(16).any(|w| w == b"[finished owner=") {
            self.cancelled = true;
            (self.on_finish)(&self.control);
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[test]
fn cancellation_during_output_cannot_split_frozen_group_or_poison_next_owner() {
    let project = Project::new();
    let control = Controller::new();
    let first = root(&control);
    let steer = queue(&control, "taken", InputKind::Steering);
    let follow = queue(&control, "follow", InputKind::FollowUp);
    let mut runtime = conversation(|_, ctx| {
        assert!(!ctx.is_cancelled());
        Ok(answer("answer"))
    });
    let mut writer = CancelOnFinished {
        control: control.clone(),
        on_finish: |control| control.cancel().unwrap(),
        bytes: vec![],
        cancelled: false,
    };
    let report = run_batch(
        &mut runtime,
        &project.request(),
        first,
        &control,
        &mut writer,
    );
    assert!(writer.cancelled);
    assert!(report.fatal_error.is_none());
    let text = output(writer.bytes);
    assert!(text.contains(&format!(
        "[finished owner=1 incorporated=[{steer}] status=ok]"
    )));
    assert!(text.contains(&format!(
        "[finished owner={follow} incorporated=[] status=ok]"
    )));
    saved(&runtime, &project);
}
#[test]
fn stop_during_frozen_output_publishes_all_discarded_receipts_before_settled() {
    let project = Project::new();
    let control = Controller::new();
    let first = root(&control);
    let steer = queue(&control, "taken", InputKind::Steering);
    let follow = queue(&control, "never", InputKind::FollowUp);
    let mut calls = 0;
    let mut runtime = conversation(|_, _| {
        calls += 1;
        assert!(calls <= 2);
        Ok(answer("answer"))
    });
    let mut writer = CancelOnFinished {
        control: control.clone(),
        on_finish: |control| {
            control.stop().unwrap();
        },
        bytes: vec![],
        cancelled: false,
    };
    let report = run_batch(
        &mut runtime,
        &project.request(),
        first,
        &control,
        &mut writer,
    );
    assert!(report.fatal_error.is_none());
    let text = output(writer.bytes);
    let finished = text
        .find(&format!(
            "[finished owner=1 incorporated=[{steer}] status=ok]"
        ))
        .unwrap();
    let discarded = text
        .find(&format!("[discarded {follow}; not executed]"))
        .unwrap();
    assert!(finished < discarded && discarded < text.find("[settled]").unwrap());
    assert_eq!(text.matches("[discarded").count(), 1);
    assert!(!text.contains(&format!("[owner {follow} started]")));
    assert_eq!(control.take_discarded().unwrap(), [] as [u64; 0]);
    saved(&runtime, &project);
}
#[test]
fn full_multi_tool_iteration_preserves_real_ids_and_payloads_before_steering() {
    let project = Project::new();
    let control = Controller::new();
    let first = root(&control);
    queue(&control, "after tools", InputKind::Steering);
    let mut calls = 0;
    let mut runtime = conversation(|request, _| {
        calls += 1;
        if calls == 1 {
            return Ok(vec![
                AssistantEvent::ToolUse {
                    id: "real-one".into(),
                    name: "echo".into(),
                    input: "{}".into(),
                },
                AssistantEvent::ToolUse {
                    id: "real-two".into(),
                    name: "echo".into(),
                    input: "{}".into(),
                },
                AssistantEvent::MessageStop,
            ]);
        }
        assert_eq!(calls, 2);
        assert_eq!(users(&request), ["root", "after tools"]);
        let ids: Vec<_> = request
            .messages
            .iter()
            .flat_map(|m| &m.blocks)
            .filter_map(|b| {
                if let ContentBlock::ToolResult {
                    tool_use_id,
                    output,
                    ..
                } = b
                {
                    assert_eq!(output, &"payload".repeat(5_000));
                    Some(tool_use_id.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(ids, ["real-one", "real-two"]);
        assert!(
            matches!(request.messages.last().unwrap().blocks[0],ContentBlock::Text{ref text}if text=="after tools")
        );
        Ok(answer("done"))
    });
    let mut bytes = Vec::new();
    let report = run_batch(
        &mut runtime,
        &project.request(),
        first,
        &control,
        &mut bytes,
    );
    assert!(report.fatal_error.is_none() && report.save_error.is_none());
    saved(&runtime, &project);
}
