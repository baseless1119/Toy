use super::*;

fn prefix(stream: &mut TcpStream, text: &str) {
    let thinking = json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"private-thinking"}});
    let event =
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":text}});
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\nevent: content_block_start\ndata: {thinking}\n\nevent: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\nevent: content_block_start\ndata: {event}\n\n").expect("stream prefix");
    stream.flush().expect("flush prefix");
}

fn until_text(client: &Client, messages: &mut Vec<Value>) {
    loop {
        let message = client.next();
        let text = message["event"]["event"] == "text_delta";
        messages.push(message);
        if text {
            return;
        }
    }
}

fn fragments(messages: &[Value], id: &str) -> Vec<String> {
    messages
        .iter()
        .filter(|m| m["request_id"] == id && m["event"]["event"] == "text_delta")
        .map(|m| m["event"]["delta"].as_str().expect("delta").to_owned())
        .collect()
}

fn assert_stream_lifecycle(messages: &[Value], id: &str, ok: bool, text_count: usize) {
    let events: Vec<_> = messages.iter().filter(|m| m["type"] == "event").collect();
    let mut expected = vec!["agent_start", "turn_start"];
    expected.extend(std::iter::repeat_n("text_delta", text_count));
    if ok {
        expected.push("turn_end");
    }
    expected.extend(["agent_end", "agent_settled"]);
    assert_eq!(
        events
            .iter()
            .map(|m| m["event"]["event"].as_str().expect("event"))
            .collect::<Vec<_>>(),
        expected
    );
    for event in &events {
        assert_eq!(event["request_id"], format!("req-{id}"));
        assert_eq!(event["run_id"], id);
        assert_eq!(event["version"], 1);
    }
    assert_eq!(events[events.len() - 2]["event"]["ok"], ok);
    let responses: Vec<_> = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m["type"] == "response" && m["request_id"] == format!("req-{id}"))
        .collect();
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0].1["ok"], ok);
    assert!(
        responses[0].0
            > messages
                .iter()
                .position(|m| m["event"]["event"] == "agent_end")
                .expect("end position")
    );
    assert!(responses[0].0 < messages.len() - 1);
    assert_eq!(
        messages.last().expect("settled")["event"]["event"],
        "agent_settled"
    );
}

fn assert_progress(messages: &[Value], id: &str) {
    let events: Vec<_> = messages
        .iter()
        .filter(|m| m["request_id"] == id && m["type"] == "event")
        .map(|m| m["event"]["event"].as_str().expect("event"))
        .collect();
    assert_eq!(events.iter().filter(|e| **e == "turn_start").count(), 1);
    assert_eq!(events.iter().filter(|e| **e == "turn_end").count(), 1);
    let pos = |name| {
        events
            .iter()
            .position(|event| *event == name)
            .expect("event position")
    };
    assert!(pos("agent_start") < pos("turn_start"));
    assert!(pos("turn_start") < pos("text_delta"));
    assert!(pos("text_delta") < pos("turn_end"));
    assert!(pos("turn_end") < pos("agent_end"));
}

#[test]
fn text_is_flushed_before_provider_completion_and_unicode_stays_in_one_record() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let (release, wait) = mpsc::channel();
    let tail = "世界\n\u{2028}\u{2029}";
    let server = std::thread::spawn(move || {
        let mut stream = accept(&listener);
        read_request(&stream);
        prefix(&mut stream, "hello ");
        wait.recv_timeout(WAIT)
            .expect("client sees flushed text before completion");
        let delta = json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":tail}});
        write!(stream, "event: content_block_delta\ndata: {delta}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n").expect("tail");
        stream.flush().expect("tail flush");
    });
    let mut client = Client::with_stream_events(&url);
    client.send(&run("live"));
    let mut messages = Vec::new();
    until_text(&client, &mut messages);
    assert_eq!(fragments(&messages, "req-live"), ["hello "]);
    assert!(!messages.iter().any(|m| m["type"] == "response"));
    release.send(()).expect("complete provider");
    messages.extend(client.settled("live"));
    assert_stream_lifecycle(&messages, "live", true, 2);
    assert_progress(&messages, "req-live");
    assert_eq!(fragments(&messages, "req-live"), ["hello ", tail]);
    assert!(!serde_json::to_string(&messages)
        .expect("records")
        .contains("private-thinking"));
    let response = messages
        .iter()
        .find(|m| m["type"] == "response")
        .expect("response");
    assert_eq!(response["result"]["message"], format!("hello {tail}"));
    let id = response["result"]["session_id"]
        .as_str()
        .expect("store flag composes");
    let (session, _) = runtime::load_session_state(&client.dir, id).expect("canonical saved state");
    assert_eq!(
        session.messages[1].blocks,
        vec![runtime::ContentBlock::Text {
            text: format!("hello {tail}")
        }]
    );
    client.finish(true);
    server.join().expect("server");
}

#[test]
fn cancelled_live_preview_is_not_saved_or_sent_in_the_next_request() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let server = std::thread::spawn(move || {
        let mut first = accept(&listener);
        read_request(&first);
        prefix(&mut first, "preview-only");
        assert_eq!(
            first.read(&mut [0; 1]).expect("cancel closes connection"),
            0
        );
        let mut second = accept(&listener);
        let request = read_request(&second);
        answer(&mut second, ANSWER);
        request
    });
    let mut client = Client::with_stream_events(&url);
    client.send(&run("partial"));
    let mut messages = Vec::new();
    until_text(&client, &mut messages);
    client.send(&cancel("cancel", "partial"));
    messages.extend(client.settled("partial"));
    assert_stream_lifecycle(&messages, "partial", false, 1);
    assert_eq!(fragments(&messages, "req-partial"), ["preview-only"]);
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "req-partial" && m["error"]["code"] == "cancelled"));
    // A failed provider response has no successful Runtime TurnEnd.
    assert!(!messages.iter().any(|m| m["event"]["event"] == "turn_end"));
    client.send(&run("recovered"));
    let recovered = client.settled("recovered");
    assert_stream_lifecycle(&recovered, "recovered", true, 1);
    assert_eq!(fragments(&recovered, "req-recovered"), ["hello"]);
    let response = recovered
        .iter()
        .find(|m| m["type"] == "response")
        .expect("response");
    let (session, _) = runtime::load_session_state(
        &client.dir,
        response["result"]["session_id"].as_str().expect("id"),
    )
    .expect("saved");
    assert_eq!(session.messages.len(), 3);
    assert!(!session.to_json().render().contains("preview-only"));
    client.finish(true);
    assert!(!server.join().expect("server")["messages"]
        .to_string()
        .contains("preview-only"));
}

#[test]
fn queued_text_keeps_request_identity_and_has_no_duplicate_final_snapshot() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let (release, wait) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let mut first = accept(&listener);
        read_request(&first);
        prefix(&mut first, "root text");
        wait.recv_timeout(WAIT).expect("queue accepted");
        write!(
            first,
            "event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
        )
        .expect("complete root");
        first.flush().expect("flush");
        drop(first);
        let mut second = accept(&listener);
        read_request(&second);
        answer(&mut second, ANSWER);
    });
    let mut client = Client::with_options(&url, "read-only", false, false, true);
    client.send(&run("batch"));
    let mut messages = Vec::new();
    until_text(&client, &mut messages);
    enqueue_and_wait(&mut client, "follow_up", "follow", &mut messages);
    release.send(()).expect("release root");
    messages.extend(client.settled("batch"));
    assert_batch(&messages, &["req-batch", "follow"]);
    assert_progress(&messages, "req-batch");
    assert_progress(&messages, "follow");
    assert_eq!(fragments(&messages, "req-batch"), ["root text"]);
    assert_eq!(fragments(&messages, "follow"), ["hello"]);
    for response in messages.iter().filter(|m| m["type"] == "response") {
        assert!(
            response["result"].get("session_id").is_none(),
            "stream flag does not opt into session routing"
        );
    }
    client.finish(true);
    server.join().expect("server");
}

#[test]
fn default_mode_does_not_emit_extended_progress_records() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let server = std::thread::spawn(move || {
        let mut stream = accept(&listener);
        read_request(&stream);
        answer(&mut stream, ANSWER);
    });
    let mut client = Client::new(&url);
    client.send(&run("legacy"));
    let messages = client.settled("legacy");
    assert_lifecycle(&messages, "legacy", true);
    assert_eq!(
        messages.len(),
        4,
        "unchanged default start/end/response/settled"
    );
    client.finish(true);
    server.join().expect("server");
}
