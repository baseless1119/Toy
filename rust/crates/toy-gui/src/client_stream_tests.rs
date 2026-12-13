use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(10);

fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + WAIT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream
                    .set_nonblocking(false)
                    .expect("blocking accepted stream");
                stream.set_read_timeout(Some(WAIT)).expect("read timeout");
                stream.set_write_timeout(Some(WAIT)).expect("write timeout");
                return stream;
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("accept: {error}"),
        }
    }
}

fn roundtrip(cancel: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let (release, wait) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let mut stream = accept(&listener);
        let mut request = BufReader::new(stream.try_clone().expect("clone"));
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert_ne!(request.read_line(&mut line).expect("header"), 0);
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().expect("content length");
            }
        }
        request.read_exact(&mut vec![0; length]).expect("body");
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\nevent: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"gui preview\"}}}}\n\n").expect("prefix");
        stream.flush().expect("flush");
        wait.recv_timeout(WAIT)
            .expect("Runtime observes first fragment before EOF");
        if cancel {
            assert_eq!(stream.read(&mut [0; 1]).expect("cancelled connection"), 0);
        } else {
            write!(stream, "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\" tail\"}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n").expect("tail");
            stream.flush().expect("tail flush");
        }
    });
    let context = RunContext::detached();
    let worker_context = context.clone();
    let (text_tx, text_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let settings = Settings {
            token: "fixture-token-not-a-credential".into(),
            base_url: url,
            model: "fixture-model".into(),
            protocol: api::ApiProtocol::Anthropic,
            ..Settings::default()
        };
        let (ui_tx, _ui_rx) = mpsc::channel();
        let client =
            GuiApiClient::new(&settings, ui_tx, Arc::new(AtomicBool::new(false))).expect("client");
        let mut runtime = runtime::ConversationRuntime::new(
            Session::new(),
            client,
            runtime::StaticToolExecutor::new(),
            runtime::PermissionPolicy::new(runtime::PermissionMode::ReadOnly),
            vec![],
        );
        let result = runtime.run_turn_in_batch("question", None, &worker_context, &mut |event| {
            if let runtime::AgentEvent::TextDelta(text) = event {
                text_tx.send(text).expect("text listener");
            }
        });
        (
            result.is_ok(),
            runtime.session().clone(),
            runtime.session_tree().clone(),
        )
    });
    assert_eq!(
        text_rx.recv_timeout(WAIT).expect("live text"),
        "gui preview"
    );
    if cancel {
        context.cancel();
    }
    release.send(()).expect("release server");
    let (ok, session, tree) = worker.join().expect("worker");
    assert_eq!(ok, !cancel);
    if cancel {
        assert_eq!(
            session.messages.len(),
            1,
            "preview is not canonical history"
        );
        assert_eq!(
            text_rx.into_iter().collect::<Vec<_>>(),
            Vec::<String>::new()
        );
    } else {
        assert_eq!(text_rx.into_iter().collect::<Vec<_>>(), [" tail"]);
        assert_eq!(
            session.messages[1].blocks,
            vec![ContentBlock::Text {
                text: "gui preview tail".into()
            }]
        );
    }
    assert_eq!(
        tree.restore_session()
            .expect("valid canonical tree")
            .messages,
        session.messages
    );
    server.join().expect("server");
}

#[test]
fn gui_provider_streams_through_runtime_before_completion_without_duplicate_text() {
    roundtrip(false);
}

#[test]
fn cancelled_gui_provider_keeps_preview_out_of_canonical_tree() {
    roundtrip(true);
}

#[test]
fn gui_provider_preserves_message_start_input_tokens_across_message_delta() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let server = std::thread::spawn(move || {
        let mut stream = accept(&listener);
        let mut reader = BufReader::new(&stream);
        let mut content_length = 0usize;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).expect("header line");
            if let Some(rest) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                content_length = rest.trim().parse().unwrap_or(0);
            }
            if line == "\r\n" || line == "\n" || line.is_empty() {
                break;
            }
        }
        if content_length > 0 {
            let mut body = vec![0u8; content_length];
            reader.read_exact(&mut body).expect("body");
        }
        let sse = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_usage\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"fixture-model\",\"content\":[],\"usage\":{\"input_tokens\":12500,\"cache_creation_input_tokens\":400,\"cache_read_input_tokens\":7100,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"ok\"}}\n\n",
            "event: content_block_stop\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"input_tokens\":0,\"output_tokens\":42}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            sse.len()
        );
        stream.write_all(head.as_bytes()).expect("headers");
        stream.write_all(sse.as_bytes()).expect("sse");
        stream.flush().expect("flush");
    });

    let settings = Settings {
        token: "fixture-token-not-a-credential".into(),
        base_url: url,
        model: "fixture-model".into(),
        protocol: api::ApiProtocol::Anthropic,
        ..Settings::default()
    };
    let (ui_tx, _ui_rx) = mpsc::channel();
    let client =
        GuiApiClient::new(&settings, ui_tx, Arc::new(AtomicBool::new(false))).expect("client");
    let mut runtime = runtime::ConversationRuntime::new(
        Session::new(),
        client,
        runtime::StaticToolExecutor::new(),
        runtime::PermissionPolicy::new(runtime::PermissionMode::ReadOnly),
        vec![],
    );
    let context = runtime::RunContext::new("gui", "usage-test", std::env::temp_dir());
    runtime
        .run_turn_in_batch("hello", None, &context, &mut |_| {})
        .expect("turn should succeed");

    let usage = runtime.session().messages[1]
        .usage
        .expect("assistant message usage");
    assert_eq!(usage.input_tokens, 12_500);
    assert_eq!(usage.cache_creation_input_tokens, 400);
    assert_eq!(usage.cache_read_input_tokens, 7_100);
    assert_eq!(usage.output_tokens, 42);
    assert_eq!(usage.context_tokens(), 20_042);
    server.join().expect("server");
}
