use super::*;

#[tokio::test]
async fn direct_connection_overrides_proxy_environment_and_survives_ca_rebuild() {
    if std::env::var_os("TOY_TRANSPORT_CHILD").is_some() {
        exercise().await;
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("proxy bind");
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
    command.args([
        "--exact",
        "transport::direct_connection_overrides_proxy_environment_and_survives_ca_rebuild",
        "--nocapture",
    ]);
    command.kill_on_drop(true);
    for key in [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        command.env(key, &proxy);
    }
    for key in ["NO_PROXY", "no_proxy"] {
        command.env(key, "");
    }
    command.env("TOY_TRANSPORT_CHILD", "1");
    let proxy_task = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut socket, _) = listener.accept().await.expect("proxy accept");
            gateway::read_complete_request(&mut socket).await;
            let body = body("via-proxy");
            socket
                .write_all(http_response("200 OK", "application/json", &body).as_bytes())
                .await
                .unwrap();
        }
    });
    let output = tokio::time::timeout(Duration::from_secs(10), command.output())
        .await
        .expect("child deadline")
        .expect("child");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"));
    tokio::time::timeout(Duration::from_secs(10), proxy_task)
        .await
        .expect("proxy deadline")
        .unwrap();
}
fn body(text: &str) -> String {
    json!({"id":"m", "type":"message", "role":"assistant", "model":"test", "content":[{"type":"text","text":text}], "usage":{"input_tokens":1,"output_tokens":1}}).to_string()
}
async fn exercise() {
    let mut server = spawn_server(
        Arc::new(Mutex::new(Vec::new())),
        vec![http_response("200 OK", "application/json", &body("direct"))],
    )
    .await;
    let client = AnthropicClient::new("fixture")
        .with_base_url(server.base_url())
        .with_retry_policy(0, Duration::ZERO, Duration::ZERO);
    assert_text(&client, "via-proxy").await;
    let client = client
        .with_no_proxy(true)
        .unwrap()
        .with_ca_certificate_from_path(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../feishu-bridge/src/ws/fixtures/root.pem"
        )))
        .unwrap();
    assert_text(&client, "direct").await;
    let client = client.with_no_proxy(false).unwrap();
    assert_text(&client, "via-proxy").await;
    tokio::time::timeout(Duration::from_secs(10), &mut server.join_handle)
        .await
        .expect("server deadline")
        .unwrap();
}
async fn assert_text(client: &AnthropicClient, expected: &str) {
    let response = tokio::time::timeout(
        Duration::from_secs(10),
        client.send_message(&sample_request(false)),
    )
    .await
    .expect("request deadline")
    .expect("request");
    assert_eq!(
        response.content,
        vec![OutputContentBlock::Text {
            text: expected.into()
        }]
    );
}
