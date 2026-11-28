#[path = "repl/codex.rs"]
mod codex;
#[path = "repl/skills.rs"]
mod skills;
#[path = "repl/support.rs"]
mod support;
use serde_json::json;
use std::io::Write;
use std::sync::mpsc;
use support::{accept, answer, blocks, listener, request, text, tool, user_texts, Toy, WAIT};

#[test]
fn real_sse_multi_tool_steering_then_follow_up_drain_on_eof_preserves_canonical_ids() {
    let (listener, url) = listener();
    let (ready, waiting) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let mut first = accept(&listener);
        request(&first);
        ready.send(()).unwrap();
        gate.recv_timeout(WAIT).unwrap();
        let pair=concat!("data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"real-one\",\"name\":\"read_file\",\"input\":{\"path\":\"one.txt\"}}}\n\n","data: {\"type\":\"content_block_stop\",\"index\":0}\n\n","data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"real-two\",\"name\":\"read_file\",\"input\":{\"path\":\"two.txt\"}}}\n\n","data: {\"type\":\"content_block_stop\",\"index\":1}\n\n","data: {\"type\":\"message_stop\"}\n\n");
        answer(&mut first, pair);
        let mut second = accept(&listener);
        let injected = request(&second);
        let contents = blocks(&injected);
        let results: Vec<_> = contents
            .iter()
            .enumerate()
            .filter(|(_, b)| b["type"] == "tool_result")
            .collect();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].1["tool_use_id"], "real-one");
        assert_eq!(results[1].1["tool_use_id"], "real-two");
        assert!(results[0].1.to_string().contains("one payload"));
        assert!(results[1].1.to_string().contains("two payload"));
        let steer = contents
            .iter()
            .position(|b| b["text"] == "steer now")
            .unwrap();
        assert!(results.iter().all(|(index, _)| *index < steer));
        text(&mut second, "root answer");
        let mut third = accept(&listener);
        let follow = request(&third);
        assert!(blocks(&follow).iter().any(|b| b["text"] == "follow later"));
        text(&mut third, "follow answer");
    });
    let mut toy = Toy::new(&url);
    std::fs::write(toy.dir.join("one.txt"), "one payload").unwrap();
    std::fs::write(toy.dir.join("two.txt"), "two payload").unwrap();
    toy.send("root");
    waiting.recv_timeout(WAIT).unwrap();
    toy.send("/steer steer now");
    toy.stdout_until("[queued 2 Steering]");
    toy.send("follow later");
    toy.stdout_until("[queued 3 FollowUp]");
    toy.eof();
    release.send(()).unwrap();
    toy.finish();
    server.join().unwrap();
    assert_eq!(
        user_texts(&toy.session()),
        ["root", "steer now", "follow later"]
    );
    let out = toy.stdout.join("\n");
    assert!(out.contains("[finished owner=1 incorporated=[2] status=ok]"));
    assert!(out.contains("[finished owner=3 incorporated=[] status=ok]"));
    assert!(!out.contains("[owner 2 started]"));
    assert_eq!(out.matches("[settled]").count(), 1);
}
#[test]
fn explicit_approval_id_is_required_and_stale_id_cannot_authorize_next_owner() {
    let (listener, url) = listener();
    let server = std::thread::spawn(move || {
        let mut first = accept(&listener);
        request(&first);
        answer(
            &mut first,
            &tool(
                "bash",
                "write-one",
                &json!({"command":"printf 'approved payload' > approved.txt"}),
            ),
        );
        let mut second = accept(&listener);
        let approved = request(&second);
        assert!(blocks(&approved).iter().any(|b| b["type"] == "tool_result"
            && b["tool_use_id"] == "write-one"
            && b["is_error"] != true));
        text(&mut second, "first answer");
        let mut third = accept(&listener);
        request(&third);
        answer(
            &mut third,
            &tool(
                "bash",
                "danger-two",
                &json!({"command":"echo must-not-run"}),
            ),
        );
        let mut fourth = accept(&listener);
        let denied = request(&fourth);
        assert!(blocks(&denied)
            .iter()
            .any(|b| b["tool_use_id"] == "danger-two" && b["is_error"] == true));
        text(&mut fourth, "second answer");
    });
    let mut toy = Toy::new(&url);
    toy.send("root");
    toy.stderr_until("Reply /approve 1 or /deny 1");
    toy.send("yes");
    toy.stderr_until("Approval pending:");
    toy.send("/follow-up later");
    toy.stdout_until("[queued 2 FollowUp]");
    toy.send("/approve 1");
    toy.stdout_until("[approval 1 reply sent]");
    toy.stderr_until("Reply /approve 2 or /deny 2");
    toy.send("/approve 1");
    toy.stderr_until("stale replies are rejected");
    toy.send("/deny 2");
    toy.stdout_until("[approval 2 reply sent]");
    toy.eof();
    toy.finish();
    server.join().unwrap();
    assert_eq!(
        std::fs::read_to_string(toy.dir.join("approved.txt")).unwrap(),
        "approved payload"
    );
    assert_eq!(user_texts(&toy.session()), ["root", "later"]);
    assert_eq!(toy.stdout.join("\n").matches("[settled]").count(), 1);
}
#[test]
fn cancellation_does_not_wait_for_sse_eof_and_next_owner_gets_fresh_context() {
    let (listener, url) = listener();
    let (ready, waiting) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let mut first = accept(&listener);
        request(&first);
        write!(first,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 1000000\r\nConnection: close\r\n\r\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"partial\"}}}}\n\n").unwrap();
        first.flush().unwrap();
        ready.send(()).unwrap();
        // Keep the first HTTP body open until a fresh owner reaches the provider.
        let mut second = accept(&listener);
        let follow = request(&second);
        assert!(blocks(&follow).iter().any(|b| b["text"] == "later"));
        text(&mut second, "fresh answer");
        drop(first);
    });
    let mut toy = Toy::new(&url);
    toy.send("root");
    waiting.recv_timeout(WAIT).unwrap();
    toy.send("later");
    toy.stdout_until("[queued 2 FollowUp]");
    toy.send("/cancel");
    toy.stdout_until("[cancel requested; pending inputs kept]");
    toy.stdout_until("[settled]");
    toy.eof();
    toy.finish();
    server.join().unwrap();
    let out = toy.stdout.join("\n");
    assert!(out.contains("[finished owner=1 incorporated=[] status=error:"));
    assert!(out.contains("[finished owner=2 incorporated=[] status=ok]"));
    assert_eq!(user_texts(&toy.session()), ["root", "later"]);
    assert!(!toy
        .session()
        .messages
        .iter()
        .flat_map(|m| &m.blocks)
        .any(|b| matches!(b,runtime::ContentBlock::Text{text}if text=="partial")));
}
#[test]
fn eof_revokes_pending_approval_and_does_not_hang_waiting_for_terminal_input() {
    let (listener, url) = listener();
    let server = std::thread::spawn(move || {
        let mut first = accept(&listener);
        request(&first);
        answer(
            &mut first,
            &tool(
                "bash",
                "never-write",
                &json!({"command":"printf never > never.txt"}),
            ),
        );
        let mut second = accept(&listener);
        let denied = request(&second);
        assert!(blocks(&denied)
            .iter()
            .any(|b| b["tool_use_id"] == "never-write" && b["is_error"] == true));
        text(&mut second, "denied by EOF");
    });
    let mut toy = Toy::new(&url);
    toy.send("root");
    toy.stderr_until("Reply /approve 1 or /deny 1");
    toy.eof();
    toy.finish();
    server.join().unwrap();
    assert!(!toy.dir.join("never.txt").exists());
    assert_eq!(user_texts(&toy.session()), ["root"]);
    assert_eq!(toy.stdout.join("\n").matches("[settled]").count(), 1);
}
#[test]
fn stop_discards_queued_input_before_settled_without_waiting_for_provider_disconnect() {
    let (listener, url) = listener();
    let (ready, waiting) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let first = accept(&listener);
        request(&first);
        ready.send(()).unwrap();
        gate.recv_timeout(WAIT).unwrap();
        drop(first);
    });
    let mut toy = Toy::new(&url);
    toy.send("root");
    waiting.recv_timeout(WAIT).unwrap();
    toy.send("never");
    toy.stdout_until("[queued 2 FollowUp]");
    toy.send("/stop");
    toy.stdout_until("[settled]");
    toy.eof();
    toy.finish();
    release.send(()).unwrap();
    server.join().unwrap();
    let out = toy.stdout.join("\n");
    assert!(out.find("[discarded 2; not executed]").unwrap() < out.find("[settled]").unwrap());
    assert_eq!(out.matches("[discarded 2;").count(), 1);
    assert!(!out.contains("[owner 2 started]"));
    assert_eq!(user_texts(&toy.session()), ["root"]);
}

#[test]
fn auxiliary_slash_runtime_uses_single_approval_broker_without_promoting_temporary_history() {
    let (listener, url) = listener();
    let server = std::thread::spawn(move || {
        let mut first = accept(&listener);
        request(&first);
        answer(
            &mut first,
            &tool(
                "bash",
                "aux-denied",
                &json!({"command":"printf never > never.txt"}),
            ),
        );
        let mut second = accept(&listener);
        let denied = request(&second);
        assert!(blocks(&denied)
            .iter()
            .any(|b| b["tool_use_id"] == "aux-denied" && b["is_error"] == true));
        text(&mut second, "helper done");
    });
    let mut toy = Toy::new(&url);
    toy.send("/bughunter input ownership");
    toy.stderr_until("Reply /approve 1 or /deny 1");
    toy.send("yes");
    toy.stderr_until("Approval pending:");
    toy.send("/follow-up not accepted into command");
    toy.stderr_until("A slash command is running");
    toy.send("/deny 1");
    toy.stdout_until("helper done");
    toy.eof();
    toy.finish();
    server.join().unwrap();
    assert!(!toy.dir.join("never.txt").exists());
    assert_eq!(toy.session().messages, vec![]);
}
