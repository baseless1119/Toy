use super::support::{accept, listener, request, user_texts, Toy};
use serde_json::{json, Value};
use std::io::Write;
use std::net::{TcpListener, TcpStream};

fn reply(socket: &mut TcpStream, body: &Value) {
    let body = body.to_string();
    write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    socket.flush().unwrap();
}

fn context_plan(listener: &TcpListener, total: usize, start: usize, revision: &str) -> Value {
    let mut socket = accept(listener);
    let context = request(&socket);
    assert_eq!(context["hashes"].as_array().unwrap().len(), total);
    assert_eq!(context["configHash"].as_str().unwrap().len(), 64);
    reply(
        &mut socket,
        &json!({"protocol":2, "startIndex":start, "revision":revision}),
    );
    context
}

#[test]
fn codex_real_repl_tool_round_trip_then_next_owner_preserves_canonical_history() {
    let (listener, url) = listener();
    let server = std::thread::spawn(move || {
        let first_context = context_plan(&listener, 1, 0, "revision-0");
        let mut socket = accept(&listener);
        let first = request(&socket);
        assert_eq!(first["messages"][0]["content"][0]["text"], "read the file");
        assert_eq!(first["requestId"], first_context["requestId"]);
        assert_eq!(first["revision"], "revision-0");
        let remote = first["sessionId"].clone();
        assert_eq!(remote, first_context["sessionId"]);
        reply(
            &mut socket,
            &json!({"threadId":"thread", "tool":{"callId":"native-call", "name":"read_file", "arguments":{"path":"one.txt"}}}),
        );
        let result_context = context_plan(&listener, 3, 2, "revision-1");
        let mut socket = accept(&listener);
        let result = request(&socket);
        assert_eq!(result["sessionId"], remote);
        assert_eq!(result["requestId"], result_context["requestId"]);
        assert_eq!(result["revision"], "revision-1");
        assert_eq!(result["messages"].as_array().unwrap().len(), 1);
        let tool_result = &result["messages"][0];
        assert_eq!(tool_result["role"], "toolResult");
        assert_eq!(tool_result["toolCallId"], "native-call");
        assert_eq!(tool_result["toolName"], "read_file");
        assert_eq!(tool_result["isError"], false);
        assert!(tool_result["content"]
            .to_string()
            .contains("fixture contents"));
        reply(
            &mut socket,
            &json!({"threadId":"thread", "text":"file read"}),
        );
        let next_context = context_plan(&listener, 5, 4, "revision-2");
        let mut socket = accept(&listener);
        let next = request(&socket);
        assert_eq!(next["sessionId"], remote);
        assert_eq!(next["requestId"], next_context["requestId"]);
        assert_eq!(next["revision"], "revision-2");
        assert_eq!(next["messages"].as_array().unwrap().len(), 1);
        assert_eq!(next["messages"][0]["content"][0]["text"], "next question");
        reply(
            &mut socket,
            &json!({"threadId":"thread", "text":"next answer"}),
        );
    });
    let mut toy = Toy::with_protocol(
        &url,
        &[("one.txt", "fixture contents")],
        false,
        &[],
        "codex",
    );
    toy.send("read the file");
    // Finished is emitted before batch settlement; it is not an idle barrier.
    toy.stdout_until("[settled]");
    assert!(toy
        .stdout
        .join("\n")
        .contains("[finished owner=1 incorporated=[] status=ok]"));
    toy.send("next question");
    toy.eof();
    toy.finish();
    server.join().unwrap();
    let session = toy.session();
    assert_eq!(user_texts(&session), ["read the file", "next question"]);
    let blocks: Vec<_> = session
        .messages
        .iter()
        .flat_map(|message| &message.blocks)
        .collect();
    assert_eq!(blocks.iter().filter(|block| matches!(block, runtime::ContentBlock::ToolUse { id, .. } if id == "native-call")).count(), 1);
    assert_eq!(blocks.iter().filter(|block| matches!(block, runtime::ContentBlock::ToolResult { tool_use_id, is_error: false, .. } if tool_use_id == "native-call")).count(), 1);
    assert!(blocks.iter().any(
        |block| matches!(block, runtime::ContentBlock::Text { text } if text == "next answer")
    ));
    // The first batch is settled before we submit another batch.
    assert_eq!(toy.stdout.join("\n").matches("[settled]").count(), 2);
}
