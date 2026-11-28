#[path = "inner_steering/failures.rs"]
mod failures;
#[path = "inner_steering/tools.rs"]
mod tools;

use super::*;
use std::fs;

fn queued(kind: &str, id: &str, run_id: &str, prompt: &str) -> Value {
    json!({"type":kind,"request_id":id,"run_id":run_id,"prompt":prompt})
}

fn query(client: &mut Client, command: &str, id: &str, seen: &mut Vec<Value>) -> Value {
    client.send(&json!({"type":command,"request_id":id}));
    loop {
        let message = client.next();
        let done = message["type"] == "response" && message["request_id"] == id;
        let result = message["result"].clone();
        if done {
            assert_eq!(message["ok"], true);
        }
        seen.push(message);
        if done {
            return result;
        }
    }
}

fn response<'a>(seen: &'a [Value], id: &str) -> &'a Value {
    let responses: Vec<_> = seen
        .iter()
        .filter(|m| m["type"] == "response" && m["request_id"] == id)
        .collect();
    assert_eq!(responses.len(), 1, "one terminal response for {id}");
    responses[0]
}

fn text(stream: &mut TcpStream, value: &str) {
    let block = json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":value}});
    let body = format!("data: {block}\n\ndata: {{\"type\":\"message_stop\"}}\n\n");
    answer(stream, &body);
}

fn user_texts(request: &Value) -> Vec<String> {
    request["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter(|m| m["role"] == "user")
        .map(|m| {
            m["content"].as_str().map_or_else(
                || {
                    m["content"]
                        .as_array()
                        .expect("blocks")
                        .iter()
                        .filter_map(|b| b["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("")
                },
                str::to_owned,
            )
        })
        .collect()
}

fn finished(seen: &[Value], ids: &[&str]) {
    for id in ids {
        response(seen, id);
    }
    assert_eq!(
        seen.iter()
            .filter(|m| m["event"]["event"] == "agent_settled")
            .count(),
        1
    );
    assert_eq!(
        seen.last().expect("last")["event"]["event"],
        "agent_settled"
    );
}

#[test]
fn discovery_wire_covers_all_flag_combinations() {
    for bits in 0..8 {
        let mut client = Client::with_mode(
            "http://127.0.0.1:1",
            "read-only",
            false,
            bits & 1 != 0,
            bits & 2 != 0,
            if bits & 4 != 0 {
                SteeringMode::Inner
            } else {
                SteeringMode::BetweenTurns
            },
        );
        let mut seen = Vec::new();
        let caps = query(&mut client, "get_capabilities", "caps", &mut seen);
        let state = query(&mut client, "get_state", "state", &mut seen);
        assert_eq!(
            caps["steering_boundary"],
            if bits & 4 != 0 {
                "between_assistant_tool_iterations"
            } else {
                "between_run_turns"
            }
        );
        assert_eq!(
            caps["max_outstanding_inputs"],
            if bits & 4 != 0 {
                json!(64)
            } else {
                Value::Null
            }
        );
        assert_eq!(caps["stream_events"], bits & 2 != 0);
        assert_eq!(
            caps["session_routing"],
            if bits & 1 != 0 {
                "existing_managed_id"
            } else {
                "metadata"
            }
        );
        assert_eq!(state["busy"], false);
        assert_eq!(seen.len(), 2, "query-only host never emits lifecycle");
        client.finish(true);
    }
}

#[test]
fn fifo_text_only_incorporation_and_follow_up_use_one_runtime_and_canonical_tree() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let (ready, waiting) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for (i, answer) in ["first", "second", "third", "follow answer"]
            .iter()
            .enumerate()
        {
            let mut stream = accept(&listener);
            requests.push(read_request(&stream));
            if i == 0 {
                ready.send(()).expect("ready");
                gate.recv_timeout(WAIT).expect("queued inputs");
            }
            text(&mut stream, answer);
        }
        requests
    });
    let mut client = Client::with_mode(&url, "read-only", false, true, true, SteeringMode::Inner);
    let mut seen = Vec::new();
    let initial = query(&mut client, "get_state", "initial", &mut seen);
    let session_id = initial["session_checkpoint"]["session_id"]
        .as_str()
        .expect("session ID")
        .to_owned();
    let mut request = run("batch");
    request["session_id"] = json!(session_id);
    client.send(&request);
    waiting.recv_timeout(WAIT).expect("first request");
    client.send(&queued("follow_up", "follow", "batch", "F"));
    client.send(&queued("steering", "s1", "batch", "S1"));
    client.send(&queued("steering", "s2", "batch", "S2"));
    let state = query(&mut client, "get_state", "queued", &mut seen);
    assert_eq!(state["active"]["unresolved_inputs"], 3);
    client.input.take(); // EOF must drain the whole accepted batch.
    release.send(()).expect("release");
    seen.extend(client.settled("batch"));
    finished(&seen, &["req-batch", "s1", "s2", "follow"]);
    for id in ["s1", "s2"] {
        assert_eq!(
            response(&seen, id)["result"],
            json!({"disposition":"incorporated","owner_request_id":"req-batch","session_id":session_id})
        );
        let events: Vec<_> = seen
            .iter()
            .filter(|m| m["request_id"] == id && m["type"] == "event")
            .collect();
        assert_eq!(
            events
                .iter()
                .map(|m| m["event"]["event"].as_str().expect("event"))
                .collect::<Vec<_>>(),
            ["turn_queued", "steering_recorded"]
        );
        let recorded =
            runtime::ProtocolMessage::decode(&events[1].to_string()).expect("typed receipt event");
        assert_eq!(
            serde_json::from_str::<Value>(&recorded.encode().expect("encode receipt"))
                .expect("roundtrip"),
            *events[1]
        );
    }
    assert_eq!(response(&seen, "req-batch")["result"]["iterations"], 3);
    assert_eq!(response(&seen, "req-batch")["result"]["message"], "third");
    assert_eq!(
        response(&seen, "follow")["result"]["message"],
        "follow answer"
    );
    let requests = server.join().expect("server");
    for (request, expected) in requests.iter().zip([
        vec!["hello"],
        vec!["hello", "S1"],
        vec!["hello", "S1", "S2"],
        vec!["hello", "S1", "S2", "F"],
    ]) {
        assert_eq!(user_texts(request), expected);
    }
    let dir = client.dir.clone();
    client.finish(true);
    let (session, tree) = runtime::load_session_state(&dir, &session_id).expect("canonical save");
    assert_eq!(session.messages.len(), 8);
    assert_eq!(
        tree.restore_session().expect("typed projection").messages,
        session.messages
    );
}

#[test]
fn steering_into_follow_up_names_current_owner_not_batch_root() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let (ready, waiting) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let server = std::thread::spawn(move || {
        for answer in ["A", "B", "C"] {
            let mut stream = accept(&listener);
            read_request(&stream);
            if answer != "C" {
                ready.send(answer).expect("ready");
                gate.recv_timeout(WAIT).expect("gate");
            }
            text(&mut stream, answer);
        }
    });
    let mut client = Client::with_mode(&url, "read-only", false, false, false, SteeringMode::Inner);
    let mut seen = Vec::new();
    client.send(&run("batch"));
    assert_eq!(waiting.recv_timeout(WAIT).expect("A"), "A");
    client.send(&queued("follow_up", "B", "batch", "B input"));
    query(&mut client, "get_state", "queued-B", &mut seen);
    release.send(()).expect("A completes");
    assert_eq!(waiting.recv_timeout(WAIT).expect("B"), "B");
    client.send(&queued("steering", "C", "batch", "C input"));
    let state = query(&mut client, "get_state", "queued-C", &mut seen);
    assert_eq!(state["active"]["request_id"], "B");
    release.send(()).expect("B continues");
    seen.extend(client.settled("batch"));
    finished(&seen, &["req-batch", "B", "C"]);
    assert_eq!(
        response(&seen, "C")["result"],
        json!({"disposition":"incorporated","owner_request_id":"B"})
    );
    assert_eq!(response(&seen, "B")["result"]["message"], "C");
    assert_eq!(seen.last().expect("settled")["request_id"], "req-batch");
    client.finish(true);
    server.join().expect("server");
}

#[test]
fn cancel_and_interrupt_after_transfer_keep_recorded_input_and_settle_once() {
    for interrupt in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        listener.set_nonblocking(true).expect("nonblocking");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let (ready, waiting) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let mut first = accept(&listener);
            read_request(&first);
            ready.send(()).expect("first ready");
            gate.recv_timeout(WAIT).expect("queue gate");
            text(&mut first, "complete first");
            let second = accept(&listener);
            let recorded_request = read_request(&second);
            ready.send(()).expect("transfer ready");
            gate.recv_timeout(WAIT).expect("cancel observed");
            drop(second);
            if !interrupt {
                for answer in ["fresh S2", "fresh follow"] {
                    let mut stream = accept(&listener);
                    read_request(&stream);
                    text(&mut stream, answer);
                }
            }
            recorded_request
        });
        let mut client =
            Client::with_mode(&url, "read-only", false, false, true, SteeringMode::Inner);
        let mut seen = Vec::new();
        client.send(&run("batch"));
        waiting.recv_timeout(WAIT).expect("first");
        for (kind, id) in [
            ("steering", "s1"),
            ("steering", "s2"),
            ("follow_up", "follow"),
        ] {
            client.send(&queued(kind, id, "batch", id));
        }
        query(&mut client, "get_state", "queued", &mut seen);
        release.send(()).expect("first reply");
        waiting.recv_timeout(WAIT).expect("transferred request");
        let state = query(&mut client, "get_state", "transferred", &mut seen);
        assert_eq!(state["active"]["transferred_inputs"], 1);
        assert_eq!(state["active"]["pending_turns"], 2);
        assert_eq!(state["active"]["unresolved_inputs"], 3);
        client.send(&json!({"type":if interrupt { "interrupt" } else { "cancel" }, "request_id":"stop", "run_id":"batch"}));
        loop {
            let message = client.next();
            let stop = message["request_id"] == "stop";
            seen.push(message);
            if stop {
                break;
            }
        }
        release.send(()).expect("cancelled provider release");
        seen.extend(client.settled("batch"));
        finished(&seen, &["req-batch", "s1", "s2", "follow", "stop"]);
        assert_eq!(
            response(&seen, "s1")["error"]["code"],
            "cancelled",
            "interrupt={interrupt}, workspace={:?}, transferred response={:#?}",
            client.dir,
            response(&seen, "s1"),
        );
        assert!(seen
            .iter()
            .any(|m| m["request_id"] == "s1" && m["event"]["event"] == "steering_recorded"));
        for id in ["s2", "follow"] {
            if interrupt {
                assert_eq!(response(&seen, id)["error"]["code"], "interrupted");
            } else {
                assert_eq!(response(&seen, id)["ok"], true);
                assert!(response(&seen, id)["result"]["disposition"].is_null());
            }
        }
        client.finish(true);
        assert_eq!(user_texts(&server.join().expect("server")), ["hello", "s1"]);
    }
}

#[test]
fn transferred_provider_failure_and_export_failure_share_owner_failure_without_rollback() {
    for save_failure in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        listener.set_nonblocking(true).expect("nonblocking");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let (ready, waiting) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let mut first = accept(&listener);
            read_request(&first);
            ready.send(()).expect("ready");
            gate.recv_timeout(WAIT).expect("queue gate");
            text(&mut first, "first");
            let mut second = accept(&listener);
            read_request(&second);
            if save_failure {
                text(&mut second, "second");
            } else {
                write!(
                    second,
                    "HTTP/1.1 400 Bad Request\r\nContent-Length: 3\r\nConnection: close\r\n\r\nbad"
                )
                .expect("provider failure");
            }
        });
        let mut client =
            Client::with_mode(&url, "read-only", false, true, false, SteeringMode::Inner);
        let mut seen = Vec::new();
        let initial = query(&mut client, "get_state", "initial", &mut seen);
        let id = initial["session_checkpoint"]["session_id"]
            .as_str()
            .expect("ID")
            .to_owned();
        client.send(&run("batch"));
        waiting.recv_timeout(WAIT).expect("first request");
        client.send(&queued("steering", "s", "batch", "record me"));
        query(&mut client, "get_state", "queued", &mut seen);
        let export = runtime::sessions_dir(&client.dir).join(format!("{id}.json"));
        if save_failure {
            fs::remove_file(&export).expect("remove startup compatibility export");
            fs::create_dir(&export).expect("block compatibility export");
        }
        release.send(()).expect("release");
        seen.extend(client.settled("batch"));
        finished(&seen, &["req-batch", "s"]);
        for request_id in ["req-batch", "s"] {
            assert_eq!(
                response(&seen, request_id)["error"]["code"],
                if save_failure {
                    "session_save_failed"
                } else {
                    "agent_error"
                }
            );
        }
        let state = query(&mut client, "get_state", "final", &mut Vec::new());
        assert_eq!(state["last_turn_save"]["ok"], !save_failure);
        assert_eq!(state["active"], Value::Null);
        let dir = client.dir.clone();
        client.finish(true);
        server.join().expect("server");
        let (session, _) = runtime::load_session_state(&dir, &id).expect("tree survives failures");
        assert_eq!(session.messages.len(), if save_failure { 4 } else { 3 });
        assert_eq!(
            session.messages[2].blocks,
            [runtime::ContentBlock::Text {
                text: "record me".into()
            }]
        );
    }
}
