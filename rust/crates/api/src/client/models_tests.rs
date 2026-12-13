use super::*;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn context_from_metadata(value: &Value, model: &str) -> Option<u32> {
    limits_from_metadata(value, model)?.context_window
}

#[test]
fn output_limits_are_independent_and_use_the_serving_provider_cap() {
    let limits = limits_from_metadata(
        &json!({
            "id": "selected", "context_length": 200_000,
            "max_output_tokens": 64_000,
            "top_provider": {"max_completion_tokens": 32_000}
        }),
        "selected",
    )
    .unwrap();
    assert_eq!(limits.context_window, Some(200_000));
    assert_eq!(limits.max_output_tokens, Some(32_000));
    let limits = limits_from_metadata(
        &json!({
            "id": "selected", "limits": {"output": 8192}
        }),
        "selected",
    )
    .unwrap();
    assert_eq!(limits.context_window, None);
    assert_eq!(limits.max_output_tokens, Some(8192));
    assert_eq!(
        limits_from_metadata(&json!({"id":"other","max_output_tokens":8192}), "selected"),
        None
    );
    for invalid in [json!(0), json!(-1), json!(u64::MAX), json!("64K")] {
        assert_eq!(
            limits_from_metadata(
                &json!({"id":"selected","max_output_tokens":invalid}),
                "selected"
            )
            .unwrap()
            .max_output_tokens,
            None
        );
    }
}

#[test]
fn accepts_explicit_limits_only_for_the_requested_model() {
    for field in [
        "context_window",
        "context_length",
        "max_context_tokens",
        "max_context_length",
        "modelContextWindow",
        "max_input_tokens",
        "max_model_len",
    ] {
        let value = json!({"data":[{"id":"other","context_window":999_000},{"id":"selected",field:128_000}]});
        assert_eq!(context_from_metadata(&value, "selected"), Some(128_000));
    }
    assert_eq!(
        context_from_metadata(
            &json!({"id":"selected","context_length":200_000,"top_provider":{"context_length":128_000}}),
            "selected"
        ),
        Some(128_000)
    );
    for value in [
        json!({"id":"selected","top_provider":{"context_length":200_000}}),
        json!({"models":[{"model":"selected","limits":{"context":200_000}}]}),
    ] {
        assert_eq!(context_from_metadata(&value, "selected"), Some(200_000));
    }
    for value in [
        json!({"id":"other","context_window":128_000}),
        json!({"context_window":128_000}),
        json!({"id":"selected","max_tokens":8192,"max_output_tokens":8192}),
        json!({"id":"selected","context_window":-1}),
        json!({"id":"selected","context_window":"128K"}),
        json!({"id":"selected","context_window":0}),
        json!({"id":"selected","context_window":u64::MAX}),
    ] {
        assert_eq!(context_from_metadata(&value, "selected"), None, "{value}");
    }
}

async fn server(responses: Vec<String>) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut requests = Vec::new();
        for response in responses {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0_u8];
                if socket.read(&mut byte).await.unwrap() == 0 {
                    break;
                }
                request.push(byte[0]);
            }
            requests.push(String::from_utf8(request).unwrap());
            socket.write_all(response.as_bytes()).await.unwrap();
        }
        requests
    });
    (base, task)
}

fn response(status: &str, body: &str) -> String {
    format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len())
}

#[tokio::test]
async fn metadata_falls_back_to_list_and_reuses_auth_protocol_and_user_agent() {
    for protocol in [
        ApiProtocol::Anthropic,
        ApiProtocol::OpenAi,
        ApiProtocol::CodexAppServer,
    ] {
        let (base, server) = server(vec![
            response("404 Not Found", "{}"),
            response(
                "200 OK",
                r#"{"data":[{"id":"selected","context_window":262144}]}"#,
            ),
        ])
        .await;
        let (base, prefix) = if protocol == ApiProtocol::OpenAi {
            (format!("{base}/compatible/v1"), "/compatible/v1/models")
        } else {
            (base, "/v1/models")
        };
        let client = AnthropicClient::new("fixture")
            .with_no_proxy(true)
            .unwrap()
            .with_base_url(base)
            .with_protocol(protocol)
            .with_user_agent(Some("metadata-fixture".into()));
        assert_eq!(client.model_context_window("selected").await, Some(262_144));
        let requests = server.await.unwrap();
        assert!(requests[0].starts_with(&format!("GET {prefix}/selected HTTP/1.1")));
        assert!(requests[1].starts_with(&format!("GET {prefix} HTTP/1.1")));
        for request in requests {
            assert!(request.contains("user-agent: metadata-fixture"));
            if protocol == ApiProtocol::Anthropic {
                assert!(request.contains("x-api-key: fixture"));
                assert!(request.contains("anthropic-version: 2023-06-01"));
            } else {
                assert!(request.contains("authorization: Bearer fixture"));
            }
        }
    }
}

#[tokio::test]
async fn lookup_merges_separate_output_and_context_metadata_without_generation() {
    let (base, server) = server(vec![
        response("200 OK", r#"{"id":"selected","max_output_tokens":4096}"#),
        response(
            "200 OK",
            r#"{"data":[{"id":"selected","context_length":200000}]}"#,
        ),
    ])
    .await;
    let client = AnthropicClient::new("fixture")
        .with_base_url(base)
        .with_no_proxy(true)
        .unwrap();
    assert_eq!(
        client.model_limits("selected").await,
        ModelLimits {
            context_window: Some(200_000),
            max_output_tokens: Some(4096),
        }
    );
    assert_eq!(server.await.unwrap().len(), 2);
}

#[tokio::test]
async fn detail_url_encodes_model_and_does_not_duplicate_anthropic_v1() {
    let (base, server) = server(vec![response(
        "200 OK",
        r#"{"id":"org/model","context_length":65536}"#,
    )])
    .await;
    let client = AnthropicClient::new("fixture")
        .with_base_url(format!("{base}/v1/"))
        .with_no_proxy(true)
        .unwrap();
    assert_eq!(client.model_context_window("org/model").await, Some(65_536));
    assert!(server.await.unwrap()[0].starts_with("GET /v1/models/org%2Fmodel HTTP/1.1"));
}

#[tokio::test]
async fn lookup_does_not_follow_redirects_or_accept_large_bodies() {
    let (base, server) = server(vec![
        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/private\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",MAX_METADATA_BYTES+1),
    ]).await;
    let client = AnthropicClient::new("fixture")
        .with_base_url(base)
        .with_no_proxy(true)
        .unwrap();
    assert_eq!(client.model_context_window("selected").await, None);
    assert_eq!(server.await.unwrap().len(), 2);
}

#[tokio::test]
async fn stalled_endpoint_has_a_bounded_lookup() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (_socket, _) = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(10)).await;
    });
    let client = AnthropicClient::new("fixture")
        .with_base_url(base)
        .with_no_proxy(true)
        .unwrap();
    assert_eq!(
        tokio::time::timeout(
            Duration::from_secs(6),
            client.model_context_window("selected")
        )
        .await
        .unwrap(),
        None
    );
    task.abort();
}

#[tokio::test]
async fn probe_model_limits_distinguishes_auth_error_and_unsupported_models_route() {
    let (base_auth, server_auth) = server(vec![
        response("401 Unauthorized", r#"{"error":"invalid token"}"#),
        response("401 Unauthorized", r#"{"error":"invalid token"}"#),
    ])
    .await;
    let client_auth = AnthropicClient::new("bad-token")
        .with_base_url(base_auth)
        .with_no_proxy(true)
        .unwrap();
    let auth_result = client_auth.probe_model_limits("selected").await;
    assert!(matches!(
        auth_result,
        Err(crate::error::ApiError::Api { status, .. }) if status.as_u16() == 401
    ));
    assert_eq!(server_auth.await.unwrap().len(), 2);

    let (base_404, server_404) = server(vec![
        response("404 Not Found", r#"{"error":"not found"}"#),
        response("404 Not Found", r#"{"error":"not found"}"#),
    ])
    .await;
    let client_404 = AnthropicClient::new("fixture")
        .with_base_url(base_404)
        .with_no_proxy(true)
        .unwrap();
    assert_eq!(
        client_404.probe_model_limits("selected").await.unwrap(),
        super::ModelProbe::UnsupportedEndpoint(404)
    );
    assert_eq!(server_404.await.unwrap().len(), 2);

    let invalid = AnthropicClient::new("fixture")
        .with_base_url("not-a-url")
        .with_no_proxy(true)
        .unwrap();
    assert!(invalid.probe_model_limits("selected").await.is_err());
}
