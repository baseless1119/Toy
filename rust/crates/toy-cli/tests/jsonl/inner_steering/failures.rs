use super::*;

#[test]
fn malformed_input_aborts_unconsumed_work_but_saves_transferred_canonical_input() {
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
        text(&mut first, "completed first");
        let second = accept(&listener);
        let recorded = read_request(&second);
        ready.send(()).expect("transferred ready");
        gate.recv_timeout(WAIT).expect("abort observed");
        drop(second);
        recorded
    });
    let mut client = Client::with_mode(&url, "read-only", false, true, true, SteeringMode::Inner);
    let mut seen = Vec::new();
    let state = query(&mut client, "get_state", "initial", &mut seen);
    let id = state["session_checkpoint"]["session_id"]
        .as_str()
        .expect("ID")
        .to_owned();
    client.send(&run("batch"));
    waiting.recv_timeout(WAIT).expect("first request");
    client.send(&queued("steering", "s", "batch", "record me"));
    client.send(&queued("follow_up", "follow", "batch", "never run"));
    query(&mut client, "get_state", "queued", &mut seen);
    release.send(()).expect("first reply");
    waiting.recv_timeout(WAIT).expect("transfer completed");
    writeln!(client.input.as_mut().expect("stdin"), "not valid JSON").expect("malformed line");
    client
        .input
        .as_mut()
        .expect("stdin")
        .flush()
        .expect("flush malformed input");
    loop {
        let message = client.next();
        let discarded = message["request_id"] == "follow" && message["type"] == "response";
        seen.push(message);
        if discarded {
            break;
        }
    }
    release.send(()).expect("abort observed");
    seen.extend(client.settled("batch"));
    finished(&seen, &["req-batch", "s", "follow"]);
    assert_eq!(response(&seen, "follow")["error"]["code"], "input_error");
    for request_id in ["req-batch", "s"] {
        assert_eq!(response(&seen, request_id)["error"]["code"], "cancelled");
    }
    client.finish(false);
    let (saved, _) = runtime::load_session_state(&client.dir, &id)
        .expect("canonical save before fatal diagnostic");
    assert_eq!(saved.messages.len(), 3);
    assert_eq!(
        saved.messages[2].blocks,
        [runtime::ContentBlock::Text {
            text: "record me".into()
        }]
    );
    assert_eq!(
        user_texts(&server.join().expect("server")),
        ["hello", "record me"]
    );
}
