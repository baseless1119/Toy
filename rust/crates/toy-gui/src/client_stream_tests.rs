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
