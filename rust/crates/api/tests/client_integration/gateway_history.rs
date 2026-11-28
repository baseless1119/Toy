use super::gateway::append_response;
use super::*;

fn context(id: &str) -> runtime::RunContext {
    runtime::RunContext::new(id, "history-run", std::env::temp_dir())
}

fn plan(start_index: usize, revision: &str) -> String {
    serde_json::json!({
        "protocol": 2,
        "startIndex": start_index,
        "revision": revision,
    })
    .to_string()
}

fn assert_normalized_history(history: &[serde_json::Value]) {
    assert_eq!(history.len(), 5);
    assert_eq!(history[0]["role"], "user");
    assert_eq!(history[0]["content"][0]["text"], "old question");
    assert_eq!(history[1]["role"], "assistant");
    assert_eq!(history[1]["content"][0]["type"], "toolCall");
    assert_eq!(history[1]["content"][0]["id"], "old-native");
    assert_eq!(history[1]["content"][0]["name"], "read_file");
    assert_eq!(history[1]["content"][0]["arguments"]["path"], "old.txt");
    assert_eq!(history[2]["role"], "toolResult");
    assert_eq!(history[2]["toolCallId"], "old-native");
    assert_eq!(history[2]["toolName"], "read_file");
    assert_eq!(history[2]["content"][0]["text"], "old full output");
    assert_eq!(history[3]["role"], "assistant");
    assert_eq!(history[3]["content"][0]["text"], "old answer");
    assert_eq!(history[4]["role"], "user");
    assert_eq!(history[4]["content"][0]["text"], "edited question");
}

#[tokio::test]
async fn fresh_session_sends_normalized_history_and_only_the_new_suffix() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let server = spawn_server(
        captured.clone(),
        vec![
            http_response("200 OK", "application/json", &plan(0, "rev-0")),
            http_response(
                "200 OK",
                "application/json",
                "{\"threadId\":\"thread-1\",\"text\":\"one\"}",
            ),
            http_response("200 OK", "application/json", &plan(6, "rev-6")),
            http_response(
                "200 OK",
                "application/json",
                "{\"threadId\":\"thread-1\",\"text\":\"two\"}",
            ),
            http_response("200 OK", "application/json", &plan(8, "rev-8")),
            http_response(
                "200 OK",
                "application/json",
                "{\"threadId\":\"thread-1\",\"text\":\"three\"}",
            ),
        ],
    )
    .await;
    let client = AnthropicClient::new("test-key")
        .with_base_url(server.base_url())
        .with_protocol(ApiProtocol::CodexAppServer);
    let mut request = gateway_request();
    request.messages = vec![
        InputMessage::user_text("old question"),
        InputMessage {
            role: "assistant".into(),
            content: vec![InputContentBlock::ToolUse {
                id: "old-native".into(),
                name: "read_file".into(),
                input: serde_json::json!({"path":"old.txt"}),
            }],
        },
        InputMessage::user_tool_result("old-native", "old full output", false),
        InputMessage {
            role: "assistant".into(),
            content: vec![InputContentBlock::Text {
                text: "old answer".into(),
            }],
        },
        InputMessage::user_text("edited question"),
    ];
    let before = request.clone();
    let owner = context("history-owner");
    let first = client
        .send_message_with_context(&request, &owner)
        .await
        .unwrap();
    assert_eq!(request, before);
    append_response(&mut request, &first);
    request
        .messages
        .push(InputMessage::user_text("next question"));
    let second = client
        .send_message_with_context(&request, &owner)
        .await
        .unwrap();
    append_response(&mut request, &second);
    request
        .messages
        .push(InputMessage::user_text("still original"));
    client
        .send_message_with_context(&request, &owner)
        .await
        .unwrap();

    let captured = captured.lock().await;
    // 3 轮 × (context + turn)
    assert_eq!(captured.len(), 6);
    let bodies: Vec<serde_json::Value> = captured
        .iter()
        .map(|r| serde_json::from_str(&r.body).unwrap())
        .collect();
    let first_history = bodies[1]["messages"].as_array().unwrap();
    assert_normalized_history(first_history);

    // 第二轮只发送网关尚未确认的后缀。
    let second_suffix = bodies[3]["messages"].as_array().unwrap();
    assert_eq!(second_suffix.len(), 1);
    assert_eq!(second_suffix[0]["role"], "user");
    assert_eq!(second_suffix[0]["content"][0]["text"], "next question");
    assert_eq!(bodies[0]["sessionId"], bodies[2]["sessionId"]);
    assert_eq!(bodies[0]["sessionId"], bodies[4]["sessionId"]);
    assert_eq!(bodies[3]["revision"], "rev-6");
}

#[tokio::test]
async fn different_local_sessions_use_different_gateway_sessions() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let server = spawn_server(
        captured.clone(),
        vec![
            http_response("200 OK", "application/json", &plan(0, "rev-0")),
            http_response(
                "200 OK",
                "application/json",
                "{\"threadId\":\"thread-a\",\"text\":\"a\"}",
            ),
            http_response("200 OK", "application/json", &plan(0, "rev-0")),
            http_response(
                "200 OK",
                "application/json",
                "{\"threadId\":\"thread-b\",\"text\":\"b\"}",
            ),
        ],
    )
    .await;
    let client = AnthropicClient::new("test-key")
        .with_base_url(server.base_url())
        .with_protocol(ApiProtocol::CodexAppServer);
    let request = gateway_request();
    client
        .send_message_with_context(&request, &context("sibling-a"))
        .await
        .unwrap();
    client
        .send_message_with_context(&request, &context("sibling-b"))
        .await
        .unwrap();

    let captured = captured.lock().await;
    let bodies: Vec<serde_json::Value> = captured
        .iter()
        .map(|r| serde_json::from_str(&r.body).unwrap())
        .collect();
    assert_ne!(bodies[0]["sessionId"], bodies[2]["sessionId"]);
}

#[tokio::test]
async fn invalid_historical_context_is_rejected_before_network() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let server = spawn_server(
        captured.clone(),
        vec![
            http_response("200 OK", "application/json", &plan(0, "rev-0")),
            http_response(
                "200 OK",
                "application/json",
                "{\"threadId\":\"fresh\",\"text\":\"ok\"}",
            ),
        ],
    )
    .await;
    let client = AnthropicClient::new("test-key")
        .with_base_url(server.base_url())
        .with_protocol(ApiProtocol::CodexAppServer);
    let owner = context("invalid-history");
    let mut request = gateway_request();
    request.messages.insert(
        0,
        InputMessage::user_tool_result("orphan", "not executable", false),
    );
    assert!(client
        .send_message_with_context(&request, &owner)
        .await
        .unwrap_err()
        .to_string()
        .contains("orphan"));
    assert!(captured.lock().await.is_empty());
    request.messages.remove(0);
    client
        .send_message_with_context(&request, &owner)
        .await
        .unwrap();
    assert_eq!(captured.lock().await.len(), 2);
}
