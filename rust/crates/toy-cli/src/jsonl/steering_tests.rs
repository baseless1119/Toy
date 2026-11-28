use super::*;
use runtime::ProtocolError;
use serde_json::{json, Value};

fn host() -> Host<Vec<u8>> {
    let mut host = super::tests::reserved_host();
    host.options.inner_steering = true;
    host.active.as_mut().expect("active").phase = Phase::Running;
    host
}

fn lines(bytes: &[u8]) -> Vec<Value> {
    String::from_utf8(bytes.to_vec())
        .expect("utf8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("wire JSON"))
        .collect()
}

fn success() -> TurnCompletion {
    TurnCompletion {
        result: Ok(json!({"message":"answer", "iterations":2})),
        save_error: None,
    }
}

fn queue(host: &mut Host<Vec<u8>>, id: &str, steering: bool) {
    host.enqueue(id.into(), "batch".into(), id.into(), steering)
        .expect("enqueue");
}

fn response<'a>(messages: &'a [Value], id: &str) -> &'a Value {
    let matches: Vec<_> = messages
        .iter()
        .filter(|m| m["type"] == "response" && m["request_id"] == id)
        .collect();
    assert_eq!(matches.len(), 1, "one terminal response for {id}");
    matches[0]
}

#[test]
fn flags_and_discovery_cover_eight_combinations_without_changing_default_shape() {
    let flags = ["--session-store", "--stream-events", "--inner-steering"];
    for bits in 0..8 {
        let mut args = vec!["jsonl".to_owned()];
        args.extend(
            flags
                .iter()
                .enumerate()
                .rev()
                .filter(|(i, _)| bits & (1 << i) != 0)
                .map(|(_, flag)| (*flag).into()),
        );
        let crate::CliAction::Jsonl {
            session_store,
            stream_events,
            inner_steering,
            ..
        } = crate::parse_args(&args).expect("flags")
        else {
            panic!("jsonl")
        };
        assert_eq!(
            (session_store, stream_events, inner_steering),
            (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0)
        );
        let mut host = host();
        host.options = HostOptions {
            session_store,
            stream_events,
            inner_steering,
        };
        let caps = host.capabilities();
        for field in ["max_outstanding_inputs", "outstanding_scope"] {
            assert_eq!(caps.get(field).is_some(), inner_steering);
        }
        let state = host.state();
        for field in ["transferred_inputs", "unresolved_inputs"] {
            assert_eq!(state["active"].get(field).is_some(), inner_steering);
        }
        assert_eq!(
            caps["steering_boundary"],
            if inner_steering {
                "between_assistant_tool_iterations"
            } else {
                "between_run_turns"
            }
        );
        assert_eq!(
            caps["max_outstanding_inputs"],
            if inner_steering {
                json!(64)
            } else {
                Value::Null
            }
        );
        assert_eq!(
            host.state()["active"]["transferred_inputs"],
            if inner_steering {
                json!(0)
            } else {
                Value::Null
            }
        );
        assert_eq!(
            caps["events"]
                .as_array()
                .expect("events")
                .contains(&json!("steering_recorded")),
            inner_steering
        );
    }
    for flag in flags {
        assert!(crate::parse_args(&["jsonl".into(), flag.into(), flag.into()]).is_err());
    }
    assert!(crate::parse_args(&[
        "jsonl".into(),
        "--inner-steering".into(),
        "--unknown".into()
    ])
    .is_err());
}

#[test]
fn transferred_inputs_hold_capacity_and_cancel_preserves_follow_up_with_fresh_context() {
    let mut host = host();
    queue(&mut host, "follow", false);
    queue(&mut host, "s1", true);
    queue(&mut host, "s2", true);
    for i in 3..64 {
        queue(&mut host, &format!("follow-{i}"), false);
    }
    assert_eq!(host.take_steering().as_deref(), Some("s1"));
    assert_eq!(host.state()["active"]["pending_turns"], 63);
    assert_eq!(host.state()["active"]["transferred_inputs"], 1);
    for i in 0..128 {
        host.dispatch(
            ProtocolMessage::GetState {
                request_id: format!("query-{i}"),
                run_id: String::new(),
            },
            std::path::Path::new("."),
        )
        .expect("query");
    }
    queue(&mut host, "overflow", true);
    assert_eq!(
        response(&lines(&host.output), "overflow")["error"]["code"],
        "queue_full"
    );
    assert_eq!(host.take_steering().as_deref(), Some("s2"));
    assert_eq!(host.state()["active"]["unresolved_inputs"], 64);
    host.control("stop".into(), "batch".into(), false)
        .expect("cancel");
    assert!(host.take_steering().is_none());
    host.record_steering().expect("record");
    host.complete_turn(success()).expect("terminal group");
    let messages = lines(&host.output);
    for id in ["root", "s1", "s2"] {
        assert_eq!(response(&messages, id)["error"]["code"], "cancelled");
    }
    let (id, prompt, context) = host.advance().expect("advance").expect("follow");
    assert_eq!((id.as_str(), prompt.as_str()), ("follow", "follow"));
    assert!(!context.is_cancelled());
    assert_eq!(host.state()["active"]["transferred_inputs"], 0);
}

#[test]
fn follow_up_owner_is_not_batch_root_and_receipt_uses_real_checkpoint_identity() {
    let mut host = host();
    host.options.session_store = true;
    host.checkpoint.session_id = "selected".into();
    queue(&mut host, "follow", false);
    host.complete_turn(success()).expect("root completed");
    host.advance().expect("advance").expect("follow");
    host.active.as_mut().expect("active").phase = Phase::Running;
    queue(&mut host, "s", true);
    assert_eq!(host.take_steering().as_deref(), Some("s"));
    host.record_steering().expect("record");
    host.complete_turn(success()).expect("follow completed");
    host.advance().expect("settled");
    let messages = lines(&host.output);
    let receipt = response(&messages, "s");
    assert_eq!(
        receipt["result"],
        json!({"disposition":"incorporated", "owner_request_id":"follow", "session_id":"selected"})
    );
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "s" && m["event"]["owner_request_id"] == "follow"));
    assert_eq!(messages.last().expect("settled")["request_id"], "root");
    assert!(!messages
        .iter()
        .any(|m| m["request_id"] == "s" && m["event"]["event"] == "agent_start"));
}

#[test]
fn default_preparing_and_cancelled_paths_never_transfer_inputs() {
    let mut host = host();
    queue(&mut host, "s", true);
    host.options.inner_steering = false;
    assert!(host.take_steering().is_none());
    host.options.inner_steering = true;
    host.active.as_mut().expect("active").phase = Phase::Preparing;
    assert!(host.take_steering().is_none());
    host.active.as_mut().expect("active").phase = Phase::Running;
    host.active.as_ref().expect("active").context.cancel();
    assert!(host.take_steering().is_none());
    assert_eq!(host.state()["active"]["pending_turns"], 1);
}

#[test]
fn interrupt_discards_only_unconsumed_work_and_settlement_waits_for_receipts() {
    let mut host = host();
    queue(&mut host, "s", true);
    queue(&mut host, "late", true);
    queue(&mut host, "follow", false);
    assert_eq!(host.take_steering().as_deref(), Some("s"));
    host.control("stop".into(), "batch".into(), true)
        .expect("interrupt");
    assert!(
        host.advance().is_err(),
        "no settlement with outstanding receipt"
    );
    queue(&mut host, "rejected", true);
    assert!(host.take_steering().is_none());
    host.record_steering().expect("record");
    host.complete_turn(success()).expect("completion");
    assert!(host.advance().expect("settled").is_none());
    let messages = lines(&host.output);
    assert_eq!(response(&messages, "s")["error"]["code"], "cancelled");
    for id in ["late", "follow"] {
        assert_eq!(response(&messages, id)["error"]["code"], "interrupted");
    }
    assert_eq!(
        response(&messages, "rejected")["error"]["code"],
        "run_interrupting"
    );
    assert_eq!(
        messages.last().expect("settled")["event"]["event"],
        "agent_settled"
    );
}

#[test]
fn group_failures_use_save_then_cancellation_then_runtime_precedence() {
    for expected in [
        "session_save_failed",
        "cancelled",
        "timed_out",
        "agent_error",
    ] {
        let mut host = host();
        queue(&mut host, "s", true);
        host.take_steering().expect("transfer");
        if expected == "timed_out" {
            let active = host.active.as_mut().expect("active");
            active.context = active
                .context
                .clone()
                .with_deadline(std::time::Instant::now());
        } else if expected != "agent_error" {
            host.active.as_ref().expect("active").context.cancel();
        }
        host.record_steering().expect("record");
        host.complete_turn(TurnCompletion {
            result: Err(ProtocolError {
                code: "agent_error".into(),
                message: "provider failed".into(),
            }),
            save_error: (expected == "session_save_failed").then(|| "export failed".into()),
        })
        .expect("complete");
        let messages = lines(&host.output);
        for id in ["root", "s"] {
            let response = response(&messages, id);
            assert_eq!(response["error"]["code"], expected);
            assert_eq!(response["result"], Value::Null);
            assert_eq!(response["ok"], false);
        }
    }
}

#[test]
fn unpolled_and_late_steering_become_fresh_owners_without_incorporation_receipts() {
    for late in [false, true] {
        let mut host = host();
        if !late {
            queue(&mut host, "s", true);
        }
        // Runtime can finish without polling (for example at its budget).
        host.active.as_mut().expect("active").phase = Phase::Finishing;
        host.complete_turn(success()).expect("root completion");
        if late {
            queue(&mut host, "s", true);
        }
        host.active.as_ref().expect("active").context.cancel();
        let (id, _, context) = host.advance().expect("advance").expect("unconsumed input");
        assert_eq!(id, "s");
        assert!(!context.is_cancelled());
        host.complete_turn(success())
            .expect("independent owner completion");
        host.advance().expect("settled");
        let messages = lines(&host.output);
        assert_eq!(response(&messages, "s")["result"]["message"], "answer");
        assert!(response(&messages, "s")["result"]["disposition"].is_null());
        assert!(!messages
            .iter()
            .any(|m| m["event"]["event"] == "steering_recorded"));
    }
}

#[test]
fn polling_is_independent_of_the_protocol_output_lock_and_poison_fails_closed() {
    let mut host = host();
    queue(&mut host, "s", true);
    let active = host.active.as_ref().expect("active");
    let inputs = Arc::clone(&active.inputs);
    let context = active.context.clone();
    let outer = Mutex::new(host);
    let _output_guard = outer.lock().expect("hold protocol lock");
    assert_eq!(
        poll_steering(&inputs, &context).expect("poll").as_deref(),
        Some("s")
    );
    let poisoned = std::panic::catch_unwind(|| {
        let _guard = inputs.lock().expect("fixture lock");
        panic!("deliberately poison only the fixture input lock");
    });
    assert!(poisoned.is_err());
    assert!(poll_steering(&inputs, &context)
        .expect_err("poison rejected")
        .to_string()
        .contains("input lock poisoned"));
    assert!(context.is_cancelled());
}

#[test]
fn repeated_request_ids_do_not_overwrite_accepted_input_ledger_entries() {
    let mut host = host();
    for _ in 0..2 {
        queue(&mut host, "root", true);
    }
    for _ in 0..2 {
        host.take_steering().expect("each input transferred");
    }
    host.record_steering().expect("record both");
    host.complete_turn(success())
        .expect("finalize each accepted input");
    let messages = lines(&host.output);
    assert_eq!(
        messages
            .iter()
            .filter(|m| m["type"] == "response" && m["request_id"] == "root")
            .count(),
        3
    );
    assert_eq!(
        messages
            .iter()
            .filter(|m| m["event"]["event"] == "steering_recorded")
            .count(),
        2
    );
    assert_eq!(host.state()["active"]["unresolved_inputs"], 0);
}

struct CancelOnEnd {
    inputs: Arc<Mutex<super::steering::Inputs>>,
    bytes: Vec<u8>,
    context: RunContext,
}
impl Write for CancelOnEnd {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert!(
            self.inputs.try_lock().is_ok(),
            "input lock must never cover stdout"
        );
        if String::from_utf8_lossy(bytes).contains("agent_end") {
            self.context.cancel();
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn cancellation_after_outcome_freeze_cannot_split_terminal_group() {
    let mut base = host();
    queue(&mut base, "s", true);
    base.take_steering().expect("transfer");
    let context = base.active.as_ref().expect("active").context.clone();
    let mut host = Host {
        output: CancelOnEnd {
            inputs: Arc::clone(&base.active.as_ref().expect("active").inputs),
            bytes: Vec::new(),
            context: context.clone(),
        },
        active: base.active,
        session_id: base.session_id,
        options: base.options,
        checkpoint: base.checkpoint,
        checkpoint_at: base.checkpoint_at,
        last_turn_save: base.last_turn_save,
    };
    host.complete_turn(success()).expect("group completion");
    assert!(
        context.is_cancelled(),
        "writer exercised post-freeze cancellation"
    );
    let messages = lines(&host.output.bytes);
    for id in ["root", "s"] {
        assert_eq!(response(&messages, id)["ok"], true);
    }
    assert_eq!(host.state()["active"]["transferred_inputs"], 0);
}
