use super::*;

pub(super) fn append_response(request: &mut MessageRequest, response: &api::MessageResponse) {
    request.messages.push(InputMessage {
        role: "assistant".to_string(),
        content: response
            .content
            .iter()
            .map(|block| match block {
                OutputContentBlock::Text { text } => InputContentBlock::Text { text: text.clone() },
                OutputContentBlock::ToolUse { id, name, input } => InputContentBlock::ToolUse {
                    id: id.clone(),
                    name: name.clone(),
                    input: input.clone(),
                },
                OutputContentBlock::Thinking { .. } => panic!("unexpected thinking"),
            })
            .collect(),
    });
}

fn gateway_client(base_url: String) -> AnthropicClient {
    AnthropicClient::new("test-key")
        .with_base_url(base_url)
        .with_protocol(ApiProtocol::CodexAppServer)
}

fn context(session: &str) -> runtime::RunContext {
    runtime::RunContext::new(session, "run-1", std::env::temp_dir())
}

fn plan(start_index: usize, revision: &str) -> String {
    serde_json::json!({
        "protocol": 2,
        "startIndex": start_index,
        "revision": revision,
    })
    .to_string()
}

#[tokio::test]
async fn edited_history_rebases_within_the_same_gateway_session() {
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
            http_response("200 OK", "application/json", &plan(0, "rev-0")),
            http_response(
                "200 OK",
                "application/json",
                "{\"threadId\":\"thread-1\",\"text\":\"two\"}",
            ),
        ],
    )
    .await;
    let context = context("rebased");
    let client = gateway_client(server.base_url());
    let mut request = gateway_request();
    let first = client
        .send_message_with_context(&request, &context)
        .await
        .expect("first");
    append_response(&mut request, &first);
    request.messages.push(InputMessage::user_text("next"));
    let mut changed = request.clone();
    changed.messages[0] = InputMessage::user_text("edited history");

    let second = gateway_client(server.base_url())
        .send_message_with_context(&changed, &context)
        .await
        .expect("a rebase keeps the session usable");
    assert_eq!(
        second.content,
        vec![OutputContentBlock::Text {
            text: "two".to_string()
        }]
    );

    let captured = captured.lock().await;
    assert_eq!(captured.len(), 4);
    let bodies = captured
        .iter()
        .map(|request| serde_json::from_str::<serde_json::Value>(&request.body).expect("body"))
        .collect::<Vec<_>>();
    assert_eq!(bodies[0]["sessionId"], bodies[2]["sessionId"]);
    assert_ne!(bodies[0]["requestId"], bodies[2]["requestId"]);
    assert_ne!(bodies[0]["hashes"], bodies[2]["hashes"]);
    assert_eq!(bodies[0]["configHash"], bodies[2]["configHash"]);
    // startIndex 0 means the gateway rebuilds from the client-supplied transcript.
    assert_eq!(bodies[3]["messages"].as_array().expect("messages").len(), 3);
    assert_eq!(
        bodies[3]["messages"][0]["content"][0]["text"],
        "edited history"
    );
}

#[tokio::test]
async fn context_overflow_rotates_the_remote_thread_for_the_next_turn() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let server = spawn_server(
        captured.clone(),
        vec![
            http_response(
                "502 Bad Gateway",
                "application/json",
                "{\"error\":\"Error running remote compact task: Codex ran out of room in the model's context window. Start a new thread or …\"}",
            ),
            http_response("200 OK", "application/json", &plan(0, "rev-0")),
            http_response(
                "200 OK",
                "application/json",
                "{\"threadId\":\"thread-2\",\"text\":\"recovered\"}",
            ),
        ],
    )
    .await;
    let client = gateway_client(server.base_url());
    let run = context("overflowed");
    let error = client
        .send_message_with_context(&gateway_request(), &run)
        .await
        .expect_err("remote thread is exhausted");
    assert!(error.to_string().contains("ran out of room"));

    let response = client
        .send_message_with_context(&gateway_request(), &run)
        .await
        .expect("a fresh remote thread recovers");
    assert_eq!(
        response.content,
        vec![OutputContentBlock::Text {
            text: "recovered".to_string()
        }]
    );

    let captured = captured.lock().await;
    let bodies = captured
        .iter()
        .map(|request| serde_json::from_str::<serde_json::Value>(&request.body).expect("body"))
        .collect::<Vec<_>>();
    assert_eq!(captured.len(), 3);
    // 失败的线程被丢弃，下一次请求使用全新的 sessionId 并整段重放历史。
    assert_ne!(bodies[0]["sessionId"], bodies[1]["sessionId"]);
    let replayed = bodies[2]["messages"]
        .as_array()
        .expect("replayed transcript")
        .as_slice();
    let empty: &[serde_json::Value] = &[];
    assert_ne!(replayed, empty);
}

#[tokio::test]
async fn changed_configuration_is_reported_but_not_rejected_locally() {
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
            http_response("200 OK", "application/json", &plan(0, "rev-0")),
            http_response(
                "200 OK",
                "application/json",
                "{\"threadId\":\"thread-1\",\"text\":\"two\"}",
            ),
        ],
    )
    .await;
    let context = context("reconfigured");
    let client = gateway_client(server.base_url());
    let mut request = gateway_request();
    client
        .send_message_with_context(&request, &context)
        .await
        .expect("first");
    request.model = "different".to_string();
    request.system = Some(api::SystemPrompt::Text("Use different tools".to_string()));

    client
        .send_message_with_context(&request, &context)
        .await
        .expect("configuration changes are rebased by the gateway");

    let captured = captured.lock().await;
    let bodies = captured
        .iter()
        .map(|request| serde_json::from_str::<serde_json::Value>(&request.body).expect("body"))
        .collect::<Vec<_>>();
    assert_ne!(bodies[0]["configHash"], bodies[2]["configHash"]);
    assert_eq!(bodies[0]["sessionId"], bodies[2]["sessionId"]);
}

#[tokio::test]
async fn gateway_failures_are_not_retried_and_retry_reuses_request_id() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let server = spawn_server(
        captured.clone(),
        vec![http_response(
            "503 Service Unavailable",
            "application/json",
            "{}",
        )],
    )
    .await;
    let client =
        gateway_client(server.base_url()).with_retry_policy(3, Duration::ZERO, Duration::ZERO);
    let run = context("context-failure");
    let error = tokio::time::timeout(
        Duration::from_secs(10),
        client.send_message_with_context(&gateway_request(), &run),
    )
    .await
    .expect("bounded POST")
    .expect_err("failed context POST");
    assert!(!matches!(error, ApiError::RetriesExhausted { .. }));
    assert!(matches!(
        error,
        ApiError::Api {
            status: reqwest::StatusCode::SERVICE_UNAVAILABLE,
            ..
        }
    ));
    assert_eq!(captured.lock().await.len(), 1);

    let captured = Arc::new(Mutex::new(Vec::new()));
    let server = spawn_server(
        captured.clone(),
        vec![
            http_response("200 OK", "application/json", &plan(0, "rev-0")),
            http_response("503 Service Unavailable", "application/json", "{}"),
            http_response("200 OK", "application/json", &plan(0, "rev-0")),
            http_response(
                "200 OK",
                "application/json",
                "{\"threadId\":\"thread-1\",\"text\":\"recovered\"}",
            ),
        ],
    )
    .await;
    let client = gateway_client(server.base_url());
    let run = context("turn-failure");
    assert!(client
        .send_message_with_context(&gateway_request(), &run)
        .await
        .is_err());
    let response = client
        .send_message_with_context(&gateway_request(), &run)
        .await
        .expect("the same turn can be retried");
    assert_eq!(
        response.content,
        vec![OutputContentBlock::Text {
            text: "recovered".to_string()
        }]
    );
    let captured = captured.lock().await;
    let bodies = captured
        .iter()
        .map(|request| serde_json::from_str::<serde_json::Value>(&request.body).expect("body"))
        .collect::<Vec<_>>();
    assert_eq!(captured.len(), 4);
    assert_eq!(bodies[0]["requestId"], bodies[2]["requestId"]);
    assert_eq!(bodies[1]["requestId"], bodies[3]["requestId"]);
}

#[tokio::test]
async fn missing_identity_and_unconfirmed_tool_result_make_no_request() {
    let client = gateway_client("http://127.0.0.1:1".to_string());
    assert!(client
        .send_message_with_context(&gateway_request(), &context(" "))
        .await
        .expect_err("identity")
        .to_string()
        .contains("identity required"));
    let mut request = gateway_request();
    request.messages = vec![InputMessage::user_tool_result("old-call", "ok", false)];
    assert!(client
        .send_message_with_context(&request, &context("old-tool"))
        .await
        .expect_err("unconfirmed tool")
        .to_string()
        .contains("orphan"));
    let context = context("cancel-before-dispatch");
    context.cancel();
    assert!(client
        .send_message_with_context(&gateway_request(), &context)
        .await
        .expect_err("cancelled")
        .to_string()
        .contains("before dispatch"));
}

#[tokio::test]
async fn body_read_cancellation_and_concurrent_writer() {
    for abort in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");
        let (ready, received) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel();
        let mut server = TestServer {
            base_url: format!("http://{address}"),
            join_handle: tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.expect("accept");
                read_complete_request(&mut socket).await;
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n{").await.expect("partial response");
                ready.send(()).expect("ready");
                released.await.expect("release");
            }),
        };
        let client = gateway_client(server.base_url());
        let context = context("blocked-body");
        let worker_client = client.clone();
        let worker_context = context.clone();
        let mut worker = tokio::spawn(async move {
            worker_client
                .send_message_with_context(&gateway_request(), &worker_context)
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), received)
            .await
            .expect("ready deadline")
            .expect("ready");
        assert!(client
            .send_message_with_context(&gateway_request(), &context)
            .await
            .expect_err("concurrent writer")
            .to_string()
            .contains("another request owns"));
        if abort {
            worker.abort();
            assert!(worker.await.expect_err("aborted").is_cancelled());
        } else {
            context.cancel();
            let error = tokio::time::timeout(Duration::from_secs(10), &mut worker)
                .await
                .expect("cancel deadline")
                .expect("worker")
                .expect_err("cancelled body read");
            assert!(error.to_string().contains("remote outcome is unknown"));
        }
        release.send(()).expect("release server");
        tokio::time::timeout(Duration::from_secs(10), &mut server.join_handle)
            .await
            .expect("server deadline")
            .expect("server");
    }
}

pub(super) async fn read_complete_request<S: tokio::io::AsyncRead + Unpin>(socket: &mut S) {
    use tokio::io::AsyncBufReadExt;
    let mut reader = tokio::io::BufReader::new(socket);
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).await.expect("header") > 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().expect("length");
                assert!(length < 64 * 1024);
            }
        }
    }
    reader
        .read_exact(&mut vec![0; length])
        .await
        .expect("complete request");
}

#[tokio::test]
async fn ca_missing_empty_invalid_and_valid_certificate_paths() {
    let directory = std::env::temp_dir().join(format!(
        "toy-ca-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir(&directory).expect("create fixture");
    let path = directory.join("ca.pem");
    assert!(matches!(
        AnthropicClient::new("test").with_ca_certificate_from_path(&path),
        Err(ApiError::Io(_))
    ));
    for bytes in [
        b"".as_slice(),
        b"not a certificate",
        b"-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----",
    ] {
        std::fs::write(&path, bytes).expect("write invalid CA");
        assert!(AnthropicClient::new("test")
            .with_ca_certificate_from_path(&path)
            .is_err());
    }
    std::fs::write(
        &path,
        include_bytes!("../../../feishu-bridge/src/ws/fixtures/root.pem"),
    )
    .expect("valid test CA");
    assert!(AnthropicClient::new("test")
        .with_ca_certificate_from_path(&path)
        .is_ok());
    let mut partial = include_bytes!("../../../feishu-bridge/src/ws/fixtures/root.pem").to_vec();
    partial.extend_from_slice(b"\n-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n");
    std::fs::write(&path, partial).expect("partial bundle");
    assert!(AnthropicClient::new("test")
        .with_ca_certificate_from_path(&path)
        .is_err());
    std::fs::remove_dir_all(directory).expect("cleanup");
}

fn rebuild_strict_direct_client(client: AnthropicClient) -> AnthropicClient {
    client
        .with_no_proxy(true)
        .unwrap()
        .with_no_proxy(false)
        .unwrap()
        .with_no_proxy(true)
        .unwrap()
        .with_accept_invalid_certs(true)
        .unwrap()
        .with_accept_invalid_certs(false)
        .unwrap()
}

#[tokio::test]
async fn custom_ca_validates_real_tls_and_hostname_without_bypassing_trust() {
    use tokio_rustls::rustls::{
        self,
        pki_types::{CertificateDer, PrivateKeyDer},
    };
    for (extra_ca, hostname, succeeds, rebuild) in [
        (true, "localhost", true, false),
        (false, "localhost", false, false),
        (true, "127.0.0.1", false, false),
        (true, "localhost", true, true),
        (true, "127.0.0.1", false, true),
    ] {
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(
                include_bytes!("../../../feishu-bridge/src/ws/fixtures/server.der").to_vec(),
            )],
            PrivateKeyDer::Pkcs8(
                include_bytes!("../../../feishu-bridge/src/ws/fixtures/server-key.der")
                    .to_vec()
                    .into(),
            ),
        )
        .expect("test cert");
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("address").port();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let mut server = TestServer {
            base_url: format!("https://{hostname}:{port}"),
            join_handle: tokio::spawn(async move {
                let (socket, _) = listener.accept().await.expect("accept");
                let connection = acceptor.accept(socket).await;
                if succeeds {
                    let mut socket = connection.expect("trusted TLS");
                    read_complete_request(&mut socket).await;
                    let body = json!({"id":"m", "type":"message", "role":"assistant", "model":"test", "content":[{"type":"text", "text":"ok"}], "usage":{"input_tokens":1, "output_tokens":1}}).to_string();
                    socket
                        .write_all(http_response("200 OK", "application/json", &body).as_bytes())
                        .await
                        .expect("response");
                    socket.shutdown().await.expect("close notify");
                } else {
                    assert!(
                        connection.is_err(),
                        "client must reject untrusted/invalid-name certificate"
                    );
                }
            }),
        };
        let mut client = AnthropicClient::new("test")
            .with_base_url(server.base_url())
            .with_retry_policy(0, Duration::ZERO, Duration::ZERO);
        if extra_ca {
            client = client
                .with_ca_certificate_from_path(std::path::Path::new(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../feishu-bridge/src/ws/fixtures/root.pem"
                )))
                .expect("extra CA");
        }
        if rebuild {
            client = rebuild_strict_direct_client(client);
        }
        let result = tokio::time::timeout(
            Duration::from_secs(10),
            client.send_message(&sample_request(false)),
        )
        .await
        .expect("TLS deadline");
        if succeeds {
            assert_eq!(
                result.expect("trusted request").content,
                vec![OutputContentBlock::Text {
                    text: "ok".to_string()
                }]
            );
        } else {
            assert!(matches!(
                result,
                Err(ApiError::RetriesExhausted { .. } | ApiError::Http(_))
            ));
        }
        tokio::time::timeout(Duration::from_secs(10), &mut server.join_handle)
            .await
            .expect("server deadline")
            .expect("server");
    }
}
