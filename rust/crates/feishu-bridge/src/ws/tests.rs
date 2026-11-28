use std::sync::Mutex;

use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;

use super::*;

mod tls;

fn connection(port: u16) -> Connection {
    Connection {
        url: format!("ws://127.0.0.1:{port}/?service_id=345"),
        ping_interval: Duration::from_secs(90),
    }
}

fn event_frame() -> Frame {
    Frame {
        seq_id: 42,
        log_id: 43,
        service: 345,
        method: 1,
        headers: vec![Header {
            key: "type".into(),
            value: "event".into(),
        }],
        payload: Some(
            serde_json::to_vec(&json!({
                "header": {"event_type": "im.message.receive_v1"},
                "event": {
                    "sender": {"sender_type": "user", "sender_id": {"open_id": "test-open-id", "user_id": null}},
                    "message": {"chat_id": "test-chat", "message_type": "text", "content": "test-content"}
                }
            }))
            .expect("event JSON"),
        ),
        payload_encoding: None,
        payload_type: None,
        log_id_new: None,
    }
}

#[tokio::test]
async fn loopback_ack_heartbeat_control_ping_and_close() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("address").port();
        let received = Arc::new(Mutex::new(Vec::new()));
        let callback_messages = received.clone();
        let callback = Arc::new(move |message| {
            callback_messages.lock().expect("messages").push(message);
        });
        let server = async {
            let (tcp, _) = listener.accept().await.expect("accept");
            let mut socket = accept_async(tcp).await.expect("upgrade");
            socket
                .send(Message::Text("ignored text".into()))
                .await
                .expect("text");
            socket
                .send(Message::Ping(b"control".to_vec().into()))
                .await
                .expect("ping");
            let event = event_frame();
            socket
                .send(Message::Binary(event.encode_to_vec().into()))
                .await
                .expect("event");
            let (mut ack, mut heartbeat, mut pong) = (false, false, false);
            while !(ack && heartbeat && pong) {
                match socket.next().await.expect("frame").expect("read frame") {
                    Message::Binary(bytes) => {
                        let frame = Frame::decode(bytes).expect("protobuf");
                        if frame.method == 0 {
                            assert!(!heartbeat, "duplicate immediate heartbeat");
                            assert_eq!(frame.service, 345);
                            assert_eq!(header_value(&frame, "type").as_deref(), Some("ping"));
                            heartbeat = true;
                        } else {
                            assert!(!ack, "duplicate ack");
                            let mut expected = event.clone();
                            expected.headers.push(Header {
                                key: "biz_rt".into(),
                                value: "0".into(),
                            });
                            expected.payload =
                                Some(br#"{"code":200,"headers":{},"data":[]}"#.to_vec());
                            assert_eq!(frame, expected);
                            ack = true;
                        }
                    }
                    Message::Pong(bytes) => {
                        assert!(!pong, "duplicate pong");
                        assert_eq!(bytes.as_ref(), b"control");
                        pong = true;
                    }
                    other => panic!("unexpected message: {other:?}"),
                }
            }
            socket.close(None).await.expect("close");
            assert!(matches!(
                socket.next().await,
                Some(Ok(Message::Close(_))) | None
            ));
        };
        let (result, ()) = tokio::join!(run_connection(connection(port), callback), server);
        assert!(result.expect_err("peer closed").contains("关闭"));
        let messages = received.lock().expect("messages");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].open_id, "test-open-id");
        assert_eq!(messages[0].chat_id, "test-chat");
        assert_eq!(messages[0].content, "test-content");
    })
    .await
    .expect("bounded transport test");
}

async fn rejected_payload(payload: Vec<u8>) -> String {
    tokio::time::timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("address").port();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.expect("accept");
            let mut socket = accept_async(tcp).await.expect("upgrade");
            // Oversized input can be rejected before the peer finishes writing.
            let _ = socket.send(Message::Binary(payload.into())).await;
        });
        let result = run_connection(
            connection(port),
            Arc::new(|_| panic!("rejected payload dispatched")),
        )
        .await;
        server.await.expect("server joined");
        result.expect_err("invalid input")
    })
    .await
    .expect("bounded rejection test")
}

#[tokio::test]
async fn invalid_protobuf_is_rejected_without_dispatch() {
    assert!(rejected_payload(vec![0xff]).await.starts_with("解析帧失败"));
}

#[tokio::test]
async fn original_sixteen_mib_frame_limit_is_preserved() {
    assert!(rejected_payload(vec![0; (16 << 20) + 1])
        .await
        .starts_with("读取长连接失败"));
}
