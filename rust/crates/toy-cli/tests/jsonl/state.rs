use super::*;
use std::fs;

fn query(client: &mut Client, kind: &str, id: &str, seen: &mut Vec<Value>) -> Value {
    client.send(&json!({"type":kind, "request_id":id}));
    loop {
        let message = client.next();
        let found = message["request_id"] == id;
        seen.push(message.clone());
        if found {
            assert_eq!(message["type"], "response");
            assert_eq!(message["run_id"], "");
            assert_eq!(message["ok"], true);
            assert!(message["error"].is_null());
            return message["result"].clone();
        }
    }
}

fn prefix(stream: &mut TcpStream) {
    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"private preview\"}}\n\n").expect("prefix");
    stream.flush().expect("flush prefix");
}

fn stop(stream: &mut TcpStream) {
    stream.write_all(b"data: {\"type\":\"content_block_stop\",\"index\":0}\n\ndata: {\"type\":\"message_stop\"}\n\n").expect("stop");
    stream.flush().expect("flush stop");
}

fn wait_for_preview(client: &Client, id: &str, seen: &mut Vec<Value>) {
    loop {
        let message = client.next();
        let found = message["request_id"] == id && message["event"]["event"] == "text_delta";
        seen.push(message);
        if found {
            return;
        }
    }
}

fn files(client: &Client) -> std::collections::BTreeMap<String, Vec<u8>> {
    fs::read_dir(runtime::sessions_dir(&client.dir))
        .expect("sessions")
        .map(|entry| {
            let entry = entry.expect("entry");
            (
                entry.file_name().to_string_lossy().into_owned(),
                fs::read(entry.path()).expect("file"),
            )
        })
        .collect()
}

#[test]
fn idle_queries_discover_opt_in_capabilities_without_provider_calls_or_writes() {
    for (store, stream) in [(false, false), (true, false), (false, true), (true, true)] {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        listener.set_nonblocking(true).expect("nonblocking");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let mut client = Client::with_options(&url, "read-only", false, store, stream);
        let mut seen = Vec::new();
        let before = query(&mut client, "get_state", "initial", &mut seen);
        assert_eq!(before["busy"], false);
        assert!(before["active"].is_null());
        assert!(before["last_turn_save"].is_null());
        assert_eq!(before["session_checkpoint"]["freshness"], "checkpoint_only");
        assert_eq!(before["session_checkpoint"]["observed_at"], "startup");
        assert_eq!(before["session_checkpoint"]["message_count"], 0);
        let disk = files(&client);
        let caps = query(&mut client, "get_capabilities", "capabilities", &mut seen);
        assert_eq!(caps["protocol_version"], 1);
        assert_eq!(
            caps["commands"],
            json!([
                "run",
                "cancel",
                "steering",
                "follow_up",
                "interrupt",
                "get_state",
                "get_capabilities"
            ])
        );
        let mut events = vec![
            "agent_start",
            "agent_end",
            "agent_settled",
            "turn_queued",
            "tool_start",
            "tool_end",
        ];
        if stream {
            events.extend(["text_delta", "turn_start", "turn_end"]);
        }
        assert_eq!(caps["events"], json!(events));
        assert_eq!(
            caps["session_routing"],
            if store {
                "existing_managed_id"
            } else {
                "metadata"
            }
        );
        assert_eq!(caps["stream_events"], stream);
        assert_eq!(caps["max_pending_turns"], 64);
        for name in [
            "parallel_batches",
            "named_session_creation",
            "arbitrary_session_paths",
            "history_api",
            "wire_run_deadline",
            "interactive_permission_approval",
            "concurrent_session_writers",
        ] {
            assert_eq!(caps[name], false);
        }
        client.send(&json!({"type":"get_state", "request_id":"correlation", "run_id":"not-an-active-batch", "session_id":"../not-a-route"}));
        let correlated = client.next();
        assert_eq!(correlated["run_id"], "not-an-active-batch");
        assert_eq!(correlated["result"], before);
        assert_eq!(files(&client), disk, "queries never persist or route");
        assert_eq!(
            seen.len(),
            2,
            "exactly one response, no lifecycle events per query"
        );
        let encoded = serde_json::to_string(&seen).expect("queries");
        assert!(!encoded.contains(&url));
        assert!(!encoded.contains(client.dir.to_str().expect("path")));
        client.finish(true);
        assert_eq!(
            listener.accept().expect_err("no provider call").kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[test]
fn active_queries_are_live_but_runtime_checkpoints_are_not_preview_history() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let (release, receive) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let mut first = accept(&listener);
        read_request(&first);
        prefix(&mut first);
        assert_eq!(first.read(&mut [0; 1]).expect("cancel closes provider"), 0);
        let mut second = accept(&listener);
        let request = read_request(&second);
        prefix(&mut second);
        receive
            .recv_timeout(WAIT)
            .expect("queries complete before provider tail");
        stop(&mut second);
        request
    });
    let mut client = Client::with_options(&url, "read-only", false, false, true);
    let mut seen = Vec::new();
    let initial = query(&mut client, "get_state", "initial", &mut seen);
    let mut request = run("batch");
    request["session_id"] = json!("untrusted/metadata/not-a-route");
    client.send(&request);
    wait_for_preview(&client, "req-batch", &mut seen);
    enqueue_and_wait(&mut client, "follow_up", "follow", &mut seen);
    let active = query(&mut client, "get_state", "active", &mut seen);
    assert_eq!(active["busy"], true);
    assert_eq!(active["active"]["phase"], "running");
    assert_eq!(active["active"]["pending_turns"], 1);
    assert_eq!(active["active"]["cancellation_requested"], false);
    assert_eq!(active["session_checkpoint"]["observed_at"], "turn_start");
    assert_eq!(
        active["session_checkpoint"]["message_count"], 0,
        "not a fabricated live message list"
    );
    assert_eq!(
        active["session_checkpoint"]["session_id"],
        initial["session_checkpoint"]["session_id"]
    );
    let caps = query(&mut client, "get_capabilities", "active-caps", &mut seen);
    assert_eq!(caps["stream_events"], true);
    assert_eq!(caps["session_routing"], "metadata");
    client.send(&cancel("cancel", "batch"));
    wait_for_preview(&client, "follow", &mut seen);
    let follow = query(&mut client, "get_state", "fresh-token", &mut seen);
    assert_eq!(follow["active"]["request_id"], "follow");
    assert_eq!(follow["active"]["root_request_id"], "req-batch");
    assert_eq!(follow["active"]["run_id"], "batch");
    assert_eq!(follow["active"]["pending_turns"], 0);
    assert_eq!(follow["active"]["cancellation_requested"], false);
    assert_eq!(
        follow["session_checkpoint"]["message_count"], 1,
        "cancelled preview is not canonical"
    );
    assert_eq!(follow["last_turn_save"]["request_id"], "req-batch");
    assert_eq!(
        follow["last_turn_save"]["ok"], true,
        "save success is not turn success"
    );
    assert!(!follow.to_string().contains("private preview"));
    release.send(()).expect("finish provider");
    seen.extend(client.settled("batch"));
    assert_batch(&seen, &["req-batch", "follow"]);
    let idle = query(&mut client, "get_state", "idle", &mut Vec::new());
    assert_eq!(idle["busy"], false);
    assert!(idle["active"].is_null());
    assert_eq!(idle["session_checkpoint"]["observed_at"], "after_save");
    assert_eq!(idle["session_checkpoint"]["message_count"], 3);
    assert_eq!(idle["last_turn_save"]["request_id"], "follow");
    assert_eq!(idle["last_turn_save"]["ok"], true);
    client.finish(true);
    let provider_request = server.join().expect("server");
    assert!(
        !provider_request.to_string().contains("private preview"),
        "cancelled preview is not replayed"
    );
}

#[test]
fn selected_tree_checkpoint_survives_export_failure_and_rejected_routing() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let (release, receive) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let mut stream = accept(&listener);
        read_request(&stream);
        prefix(&mut stream);
        receive
            .recv_timeout(WAIT)
            .expect("queries finish before provider tail");
        stop(&mut stream);
    });
    let mut client = Client::with_options(&url, "read-only", false, true, true);
    let mut seen = Vec::new();
    query(&mut client, "get_state", "initial", &mut seen);
    super::session_routing::seed(&client, "selected");
    let path = runtime::sessions_dir(&client.dir).join("selected.json");
    runtime::Session::new()
        .save_to_path(&path)
        .expect("stale compatibility export");
    let mut request = run("batch");
    request["session_id"] = json!("selected");
    client.send(&request);
    wait_for_preview(&client, "req-batch", &mut seen);
    let active = query(&mut client, "get_state", "selected-state", &mut seen);
    assert_eq!(active["session_checkpoint"]["session_id"], "selected");
    assert_eq!(
        active["session_checkpoint"]["message_count"], 4,
        "canonical tree, not empty export"
    );
    assert_eq!(active["session_checkpoint"]["archived_message_count"], 1);
    fs::remove_file(&path).expect("remove export");
    fs::create_dir(&path).expect("block export after tree commit");
    release.send(()).expect("finish provider");
    seen.extend(client.settled("batch"));
    assert_batch(&seen, &["req-batch"]);
    assert!(seen
        .iter()
        .any(|m| m["request_id"] == "req-batch" && m["error"]["code"] == "session_save_failed"));
    let failed = query(&mut client, "get_state", "failed-save", &mut Vec::new());
    assert_eq!(failed["busy"], false);
    assert_eq!(failed["last_turn_save"]["ok"], false);
    assert_eq!(failed["session_checkpoint"]["message_count"], 6);
    assert_eq!(failed["session_checkpoint"]["observed_at"], "after_save");
    let (session, tree) = runtime::load_session_state(&client.dir, "selected")
        .expect("tree may commit despite failed export");
    assert_eq!(session.messages.len(), 6);
    assert_eq!(
        failed["session_checkpoint"]["active_entry_id"],
        tree.active_entry_id().expect("active leaf")
    );
    assert!(
        failed.to_string().len() < 4096,
        "no full history or 150KB tool payload"
    );
    let mut rejected = run("unknown");
    rejected["session_id"] = json!("unknown");
    client.send(&rejected);
    let rejection = client.settled("unknown");
    assert_eq!(rejection.len(), 2, "response and settlement, no fake turn");
    assert_eq!(rejection[0]["error"]["code"], "session_not_found");
    let after_rejection = query(&mut client, "get_state", "after-rejection", &mut Vec::new());
    assert_eq!(
        after_rejection, failed,
        "failed routing cannot select a different canonical checkpoint"
    );
    assert!(path.is_dir(), "queries never retry or repair persistence");
    client.finish(true);
    server.join().expect("server");
}
