use super::*;

fn tool_pair() -> String {
    let mut body = String::new();
    for (index, id, path) in [(0, "pair-one", "one.txt"), (1, "pair-two", "two.txt")] {
        let start = json!({"type":"content_block_start","index":index,"content_block":{"type":"tool_use","id":id,"name":"read_file","input":{"path":path}}});
        let stop = json!({"type":"content_block_stop","index":index});
        write!(body, "data: {start}\n\ndata: {stop}\n\n").expect("write body");
    }
    body.push_str("data: {\"type\":\"message_stop\"}\n\n");
    body
}

fn assert_complete_exchange_before_input(request: &Value) {
    let blocks: Vec<_> = request["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .flat_map(|m| m["content"].as_array().expect("blocks"))
        .collect();
    let results: Vec<_> = blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| b["type"] == "tool_result")
        .collect();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].1["tool_use_id"], "pair-one");
    assert_eq!(results[1].1["tool_use_id"], "pair-two");
    assert!(results[0].1.to_string().contains("one payload"));
    assert!(results[1].1.to_string().contains("two payload"));
    let injected = blocks
        .iter()
        .position(|b| b["text"] == "steer now")
        .expect("steering input");
    assert!(results.iter().all(|(index, _)| *index < injected));
}

#[test]
fn multi_tool_iteration_finishes_before_fifo_steering_is_sent_to_provider() {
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
        answer(&mut first, &tool_pair());
        let mut second = accept(&listener);
        let request = read_request(&second);
        text(&mut second, "both tools completed");
        request
    });
    let mut client = Client::with_mode(&url, "read-only", false, false, true, SteeringMode::Inner);
    fs::write(client.dir.join("one.txt"), "one payload").expect("first tool fixture");
    fs::write(client.dir.join("two.txt"), "two payload").expect("second tool fixture");
    let mut seen = Vec::new();
    client.send(&run("batch"));
    waiting.recv_timeout(WAIT).expect("first request");
    client.send(&queued("steering", "s", "batch", "steer now"));
    query(&mut client, "get_state", "queued", &mut seen);
    release.send(()).expect("release");
    seen.extend(client.settled("batch"));
    finished(&seen, &["req-batch", "s"]);
    let tool_ends: Vec<_> = seen
        .iter()
        .filter(|m| m["event"]["event"] == "tool_end")
        .collect();
    assert_eq!(tool_ends.len(), 2);
    assert!(tool_ends.iter().all(|m| m["event"]["ok"] == true));
    let recorded = seen
        .iter()
        .position(|m| m["event"]["event"] == "steering_recorded")
        .expect("recorded");
    assert!(seen
        .iter()
        .enumerate()
        .filter(|(_, m)| m["event"]["event"] == "tool_end")
        .all(|(index, _)| index < recorded));
    assert_eq!(
        response(&seen, "s")["result"]["owner_request_id"],
        "req-batch"
    );
    client.finish(true);
    assert_complete_exchange_before_input(&server.join().expect("server"));
}
