use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

#[path = "jsonl/inner_steering.rs"]
mod inner_steering;
#[path = "jsonl/session_routing.rs"]
mod session_routing;
#[path = "jsonl/state.rs"]
mod state;
#[path = "jsonl/stream_events.rs"]
mod stream_events;

const WAIT: Duration = Duration::from_secs(10);
static WORKSPACE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn create_workspace(parent: &Path, timestamp: u128) -> PathBuf {
    let sequence = WORKSPACE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let dir = parent.join(format!(
        "toy-jsonl-{}-{timestamp}-{sequence}",
        std::process::id(),
    ));
    std::fs::create_dir(&dir).expect("exclusive temporary workspace");
    dir
}

#[test]
fn fixture_workspaces_are_exclusive_even_with_identical_timestamps() {
    let parent = create_workspace(
        &std::env::temp_dir(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    );
    let threads: Vec<_> = (0..32)
        .map(|_| {
            let parent = parent.clone();
            std::thread::spawn(move || create_workspace(&parent, 0))
        })
        .collect();
    let dirs: std::collections::BTreeSet<_> = threads
        .into_iter()
        .map(|thread| thread.join().expect("workspace creator"))
        .collect();
    assert_eq!(
        dirs.len(),
        32,
        "timestamps must not be the uniqueness primitive"
    );
    assert!(dirs.iter().all(|dir| dir.is_dir()));
    std::fs::remove_dir_all(parent).expect("fixture cleanup");
}
const ANSWER: &str = concat!(
    "event: content_block_start\n",
    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"hello\"}}\n\n",
    "event: message_stop\n",
    "data: {\"type\":\"message_stop\"}\n\n",
);

#[derive(Clone, Copy)]
enum SteeringMode {
    BetweenTurns,
    Inner,
}

struct Client {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<String>,
    errors: Receiver<String>,
    dir: PathBuf,
}

impl Client {
    fn new(url: &str) -> Self {
        Self::with_permission(url, "read-only")
    }

    fn with_permission(url: &str, permission: &str) -> Self {
        Self::with_process_trace(url, permission, false)
    }

    fn with_process_trace(url: &str, permission: &str, trace: bool) -> Self {
        Self::with_options(url, permission, trace, false, false)
    }

    fn with_store(url: &str) -> Self {
        Self::with_options(url, "read-only", false, true, false)
    }

    fn with_stream_events(url: &str) -> Self {
        Self::with_options(url, "read-only", false, true, true)
    }

    fn with_options(url: &str, permission: &str, trace: bool, store: bool, stream: bool) -> Self {
        Self::with_mode(
            url,
            permission,
            trace,
            store,
            stream,
            SteeringMode::BetweenTurns,
        )
    }

    fn with_mode(
        url: &str,
        permission: &str,
        trace: bool,
        store: bool,
        stream: bool,
        steering: SteeringMode,
    ) -> Self {
        let dir = create_workspace(
            &std::env::temp_dir(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos(),
        );
        let mut command = Command::new(env!("CARGO_BIN_EXE_toy"));
        command.args(["--permission-mode", permission, "jsonl"]);
        if store {
            command.arg("--session-store");
        }
        if stream {
            command.arg("--stream-events");
        }
        if matches!(steering, SteeringMode::Inner) {
            command.arg("--inner-steering");
        }
        let mut child = command
            .current_dir(&dir)
            .env("HOME", &dir)
            .env("USERPROFILE", &dir)
            .env("ANTHROPIC_API_KEY", "test-api-key")
            .env("ANTHROPIC_BASE_URL", url)
            .env("TOY_API_PROTOCOL", "anthropic")
            .env("TOY_PROCESS_TRACE", if trace { "1" } else { "0" })
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env("no_proxy", "127.0.0.1,localhost")
            .env_remove("TOY_TOKEN_FILE")
            .env_remove("ANTHROPIC_AUTH_TOKEN")
            .env_remove("TOY_VERIFY_COMMAND")
            .env_remove("TOY_AUTO_COMPACT_INPUT_TOKENS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn toy");
        let input = child.stdin.take();
        let stdout = child.stdout.take().expect("stdout");
        let stderr = child.stderr.take().expect("stderr");
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if sender.send(line.expect("read stdout")).is_err() {
                    break;
                }
            }
        });
        let (sender, errors) = mpsc::channel();
        std::thread::spawn(move || {
            let mut text = String::new();
            BufReader::new(stderr)
                .read_to_string(&mut text)
                .expect("stderr read");
            let _ = sender.send(text);
        });
        Self {
            child,
            input,
            lines,
            errors,
            dir,
        }
    }

    fn send(&mut self, value: &Value) {
        let input = self.input.as_mut().expect("stdin");
        writeln!(input, "{value}").expect("write request");
        input.flush().expect("flush request");
    }

    fn next(&self) -> Value {
        let line = self
            .lines
            .recv_timeout(WAIT)
            .expect("JSONL response before deadline");
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("non-protocol stdout: {line:?}: {error}"))
    }

    fn settled(&self, id: &str) -> Vec<Value> {
        let mut messages = Vec::new();
        loop {
            let value = self.next();
            let settled = value["run_id"] == id && value["event"]["event"] == "agent_settled";
            messages.push(value);
            if settled {
                return messages;
            }
        }
    }

    fn finish(&mut self, success: bool) {
        let errors = self.finish_stderr(success);
        if success {
            assert!(errors.is_empty(), "unexpected stderr: {errors}");
        } else {
            assert!(
                !errors.is_empty(),
                "malformed input needs stderr diagnostic"
            );
        }
    }

    fn finish_stderr(&mut self, success: bool) -> String {
        self.input.take();
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait().expect("poll exit") {
                assert_eq!(status.success(), success);
                break;
            }
            assert!(Instant::now() < deadline, "host did not exit on EOF");
            std::thread::sleep(Duration::from_millis(10));
        }
        let errors = self.errors.recv_timeout(WAIT).expect("stderr closes");
        assert_eq!(
            self.lines.try_iter().collect::<Vec<_>>(),
            Vec::<String>::new()
        );
        errors
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if std::thread::panicking() {
            // Never erase checkpoint/temp-file evidence while unwinding a failure.
            // This is a scripted-provider fixture, not a user's project/config.
            eprintln!(
                "JSONL test fixture retained after failure: {} (child pid={})",
                self.dir.display(),
                self.child.id()
            );
        } else if let Err(error) = std::fs::remove_dir_all(&self.dir) {
            eprintln!(
                "JSONL fixture cleanup failed: {} (child pid={}, kind={:?}, os={:?}): {error}",
                self.dir.display(),
                self.child.id(),
                error.kind(),
                error.raw_os_error()
            );
        }
    }
}

#[test]
fn client_cleanup_retains_only_failed_fixture() {
    for fail in [false, true] {
        let mut client = Client::new("http://127.0.0.1:1");
        // Exercise a running host, not a process killed during native startup.
        client.send(&json!({"type":"get_capabilities", "request_id":"cleanup-ready"}));
        let ready = client.next();
        assert_eq!(ready["type"], "response");
        assert_eq!(ready["request_id"], "cleanup-ready");
        assert_eq!(ready["ok"], true);
        if !fail {
            // Normal completion must finish EOF and drain both pipes before Drop.
            client.finish(true);
        }
        let dir = client.dir.clone();
        let probe = dir.join("checkpoint-evidence.fixture");
        std::fs::write(&probe, b"scripted fixture evidence").expect("probe");
        let result = std::thread::spawn(move || {
            let _client = client;
            assert!(!fail, "intentional fixture-cleanup probe");
        })
        .join();
        if fail {
            let panic = result.expect_err("fixture must unwind");
            assert_eq!(
                panic.downcast_ref::<&str>(),
                Some(&"intentional fixture-cleanup probe")
            );
            assert_eq!(
                std::fs::read(&probe).expect("failed fixture is preserved"),
                b"scripted fixture evidence"
            );
            std::fs::remove_dir_all(&dir).expect("remove regression fixture after inspection");
        } else {
            result.expect("normal fixture cleanup");
            assert!(!dir.exists(), "successful fixture must be removed");
        }
    }
}

fn run(id: &str) -> Value {
    json!({"type":"run", "request_id":format!("req-{id}"), "run_id":id, "prompt":"hello"})
}

fn cancel(request_id: &str, id: &str) -> Value {
    json!({"type":"cancel", "request_id":request_id, "run_id":id})
}

fn read_request(stream: &TcpStream) -> Value {
    stream.set_read_timeout(Some(WAIT)).expect("read deadline");
    let mut reader = BufReader::new(stream);
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).expect("HTTP header"), 0);
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().expect("content length");
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("request body");
    serde_json::from_slice(&body).expect("JSON request body")
}

fn answer(stream: &mut TcpStream, body: &str) {
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).expect("HTTP response");
    stream.flush().expect("response flush");
}

#[derive(Clone, Copy)]
enum Stall {
    Headers,
    Stream,
    Retry,
}

fn cancellation_roundtrip(stall: Stall) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("mock listener");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let (started, ready) = mpsc::channel();
    let (closed, disconnected) = mpsc::channel();
    // The server has a bounded lifetime even if the client test panics.
    listener.set_nonblocking(true).expect("nonblocking accept");
    let server = std::thread::spawn(move || {
        let mut first = accept(&listener);
        read_request(&first);
        match stall {
            Stall::Headers => {}
            Stall::Stream => {
                write!(first, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 1000000\r\n\r\n: keepalive\n\n").expect("SSE headers");
                first.flush().expect("SSE flush");
            }
            Stall::Retry => {
                write!(first, "HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nRetry-After: 30\r\nConnection: close\r\n\r\n").expect("retry response");
                first.flush().expect("retry flush");
            }
        }
        started.send(()).expect("notify request");
        if !matches!(stall, Stall::Retry) {
            let mut buffer = [0; 1];
            assert_eq!(
                first
                    .read(&mut buffer)
                    .expect("client closes cancelled HTTP connection"),
                0
            );
        }
        drop(first);
        closed.send(()).expect("notify disconnect");
        let mut second = accept(&listener);
        read_request(&second);
        answer(&mut second, ANSWER);
    });
    let mut client = Client::new(&url);
    client.send(&run("one"));
    ready.recv_timeout(WAIT).expect("provider received request");
    // A wrong id cannot affect the active turn, and concurrent turns are bounded.
    client.send(&cancel("wrong", "missing"));
    client.send(&run("busy"));
    let before = Instant::now();
    client.send(&cancel("stop", "one"));
    let messages = client.settled("one");
    assert!(
        before.elapsed() < WAIT,
        "cancel waited for provider completion"
    );
    disconnected
        .recv_timeout(WAIT)
        .expect("provider request released");
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "wrong" && m["error"]["code"] == "cancel_not_active"));
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "req-busy" && m["error"]["code"] == "run_active"));
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "stop" && m["ok"] == true));
    assert_lifecycle(&messages, "one", false);
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "req-one" && m["error"]["code"] == "cancelled"));

    // Cancellation is scoped to one RunContext, not a sticky host flag.
    client.send(&run("two"));
    let messages = client.settled("two");
    assert_lifecycle(&messages, "two", true);
    assert!(messages.iter().any(|m| m["result"]["message"] == "hello"));
    client.send(&cancel("late", "one"));
    assert_eq!(client.next()["error"]["code"], "cancel_not_active");
    client.finish(true);
    server.join().expect("mock server");
}

fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + WAIT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                // Windows inherits FIONBIO from the nonblocking listener.
                stream.set_nonblocking(false).expect("blocking connection");
                return stream;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(Instant::now() < deadline, "expected provider request");
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("accept: {error}"),
        }
    }
}

fn assert_lifecycle(messages: &[Value], id: &str, ok: bool) {
    let events: Vec<_> = messages
        .iter()
        .filter(|m| m["run_id"] == id && m["type"] == "event")
        .map(|m| m["event"]["event"].as_str().expect("event name"))
        .collect();
    assert_eq!(events, ["agent_start", "agent_end", "agent_settled"]);
    let end = messages
        .iter()
        .find(|m| m["event"]["event"] == "agent_end")
        .expect("end");
    assert_eq!(end["event"]["ok"], ok);
    let response = messages
        .iter()
        .position(|m| m["request_id"] == format!("req-{id}") && m["type"] == "response")
        .expect("run response");
    assert!(
        response
            > messages
                .iter()
                .position(|m| m["event"]["event"] == "agent_end")
                .expect("end index")
    );
    assert!(
        response < messages.len() - 1,
        "response precedes settlement"
    );
    for message in messages.iter().filter(|m| m["type"] == "event") {
        assert_eq!(message["version"], 1);
    }
}

#[test]
fn cancels_while_waiting_for_http_headers_and_reuses_host() {
    cancellation_roundtrip(Stall::Headers);
}

#[test]
fn cancels_silent_sse_and_reuses_host() {
    cancellation_roundtrip(Stall::Stream);
}

#[test]
fn cancels_provider_retry_and_reuses_host() {
    cancellation_roundtrip(Stall::Retry);
}

fn tool_response(tool: &str, input: &Value) -> String {
    format!(
        "event: content_block_start\ndata: {}\n\nevent: content_block_stop\ndata: {}\n\nevent: message_stop\ndata: {}\n\n",
        json!({"type":"content_block_start", "index":0, "content_block":{
            "type":"tool_use", "id":"call-one", "name":tool, "input":input,
        }}),
        json!({"type":"content_block_stop", "index":0}),
        json!({"type":"message_stop"}),
    )
}

// Windows shell tests share the Git Bash/MSYS installation. Do not race
// process-tree termination against another test's shell initialization.
#[cfg(windows)]
fn shell_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[test]
fn process_trace_stays_on_stderr_without_command_content() {
    #[cfg(windows)]
    let _guard = shell_test_lock();
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let mut client = Client::with_process_trace(&url, "danger-full-access", true);
    let body = tool_response(
        "bash",
        &json!({"command":"printf 'private-trace-marker\\n'", "timeout":3000}),
    );
    let server = std::thread::spawn(move || {
        for body in [body.as_str(), ANSWER] {
            let mut stream = accept(&listener);
            read_request(&stream);
            answer(&mut stream, body);
        }
    });
    client.send(&run("trace"));
    let messages = client.settled("trace");
    let tool_end = messages
        .iter()
        .find(|message| message["event"]["event"] == "tool_end")
        .expect("tool end");
    assert_eq!(tool_end["event"]["ok"], true);
    let errors = client.finish_stderr(true);
    let traces: Vec<Value> = errors
        .lines()
        .map(|line| serde_json::from_str(line).expect("trace JSON"))
        .collect();
    assert_ne!(traces, Vec::<Value>::new());
    assert!(traces
        .iter()
        .all(|trace| trace["kind"] == "toy.process_trace"));
    assert!(traces
        .iter()
        .any(|trace| trace["stage"] == "runtime_drop_done"));
    assert!(!errors.contains("private-trace-marker"));
    assert!(!errors.contains("test-api-key"));
    assert!(!errors.contains(client.dir.to_string_lossy().as_ref()));
    server.join().expect("server");
}

fn tool_roundtrip(cancel_run: bool) {
    #[cfg(windows)]
    let _guard = shell_test_lock();
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let mut client = Client::with_permission(&url, "danger-full-access");
    let marker = client
        .dir
        .join("started")
        .to_string_lossy()
        .replace('\\', "/");
    let command = if cfg!(windows) {
        format!("powershell.exe -NoProfile -NonInteractive -Command 'Set-Content -LiteralPath \"{marker}\" -Value ready; Start-Sleep -Seconds 30'")
    } else {
        // Keep a descendant alive so cancelling only the shell cannot pass.
        format!("printf ready > '{marker}'; sleep 30 & wait")
    };
    let body = tool_response(
        "bash",
        &json!({"command":command, "timeout":if cancel_run { 30000 } else { 500 }}),
    );
    let server = std::thread::spawn(move || {
        let mut stream = accept(&listener);
        read_request(&stream);
        answer(&mut stream, &body);
        drop(stream);
        if !cancel_run {
            let mut stream = accept(&listener);
            read_request(&stream);
            answer(&mut stream, ANSWER);
        }
    });
    client.send(&run("tool"));
    let mut messages = Vec::new();
    loop {
        let message = client.next();
        let started = message["event"]["event"] == "tool_start";
        messages.push(message);
        if started {
            break;
        }
    }
    if cancel_run {
        let deadline = Instant::now() + WAIT;
        while !client.dir.join("started").exists() {
            assert!(
                Instant::now() < deadline,
                "shell command must actually start"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        client.send(&cancel("stop-tool", "tool"));
    }
    messages.extend(client.settled("tool"));
    let tool_end = messages
        .iter()
        .find(|m| m["event"]["event"] == "tool_end")
        .expect("tool end");
    assert_eq!(tool_end["event"]["cancelled"], cancel_run);
    assert_eq!(tool_end["event"]["timed_out"], !cancel_run);
    assert_eq!(tool_end["event"]["ok"], false);
    assert!(tool_end["event"]["duration_ms"].as_u64().expect("duration") < 10000);
    let events: Vec<_> = messages
        .iter()
        .filter(|m| m["type"] == "event")
        .map(|m| m["event"]["event"].as_str().expect("event"))
        .collect();
    assert_eq!(
        events,
        [
            "agent_start",
            "tool_start",
            "tool_end",
            "agent_end",
            "agent_settled"
        ]
    );
    let response = messages
        .iter()
        .find(|m| m["request_id"] == "req-tool" && m["type"] == "response")
        .expect("response");
    assert_eq!(response["ok"], !cancel_run);
    if cancel_run {
        assert_eq!(response["error"]["code"], "cancelled");
    }
    client.finish(true);
    server.join().expect("server");
}

#[test]
fn cancels_running_tool_and_descendants_with_live_events() {
    tool_roundtrip(true);
}

#[test]
fn tool_timeout_is_not_reported_as_user_cancellation() {
    tool_roundtrip(false);
}

#[test]
fn permission_denial_does_not_prompt_or_consume_protocol_input() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let body = tool_response("write_file", &json!({"path":"forbidden", "content":"no"}));
    let server = std::thread::spawn(move || {
        let mut stream = accept(&listener);
        read_request(&stream);
        answer(&mut stream, &body);
        drop(stream);
        let mut stream = accept(&listener);
        read_request(&stream);
        answer(&mut stream, ANSWER);
    });
    let mut client = Client::new(&url);
    client.send(&run("denied"));
    let messages = client.settled("denied");
    assert_eq!(
        messages.last().expect("settled")["event"]["event"],
        "agent_settled"
    );
    assert!(!client.dir.join("forbidden").exists());
    client.send(&cancel("after-denial", "denied"));
    assert_eq!(client.next()["error"]["code"], "cancel_not_active");
    client.finish(true);
    server.join().expect("server");
}

#[test]
fn malformed_input_has_no_protocol_or_human_stdout() {
    let mut client = Client::new("http://127.0.0.1:1");
    writeln!(client.input.as_mut().expect("stdin"), "not json").expect("bad input");
    client.finish(false);
}

#[test]
fn provider_failure_has_exactly_one_end_and_settled() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let server = std::thread::spawn(move || {
        let mut stream = accept(&listener);
        read_request(&stream);
        write!(
            stream,
            "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .expect("failure response");
    });
    let mut client = Client::new(&url);
    client.send(&run("failed"));
    let messages = client.settled("failed");
    assert_lifecycle(&messages, "failed", false);
    assert!(messages.iter().any(|m| m["error"]["code"] == "agent_error"));
    client.finish(true);
    server.join().expect("server");
}

#[test]
fn inactive_cancel_and_unsupported_messages_are_structured_errors() {
    let mut client = Client::new("http://127.0.0.1:1");
    client.send(&cancel("idle", "absent"));
    assert_eq!(client.next()["error"]["code"], "cancel_not_active");
    client.send(&json!({"type":"event", "request_id":"bad", "run_id":"absent", "version":1, "event":{"event":"agent_start"}}));
    assert_eq!(client.next()["error"]["code"], "unsupported_message");
    client.finish(true);
}

#[test]
fn eof_drains_run_and_blank_lines_are_ignored() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let server = std::thread::spawn(move || {
        let mut stream = accept(&listener);
        read_request(&stream);
        answer(&mut stream, ANSWER);
    });
    let mut client = Client::new(&url);
    writeln!(client.input.as_mut().expect("stdin"), "\n ").expect("blank lines");
    client.send(&run("eof"));
    client.input.take();
    assert_lifecycle(&client.settled("eof"), "eof", true);
    client.finish(true);
    server.join().expect("server");
}

#[derive(Clone, Copy)]
enum FirstReply {
    Success,
    Cancelled,
    Failure,
    Retry,
}

struct QueueFixture {
    client: Client,
    release: mpsc::Sender<()>,
    requests: Receiver<Value>,
    server: std::thread::JoinHandle<()>,
}

impl QueueFixture {
    fn new(reply: FirstReply, subsequent_turns: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        listener.set_nonblocking(true).expect("nonblocking");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let (release, gate) = mpsc::channel();
        let (sender, requests) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let mut first = accept(&listener);
            sender.send(read_request(&first)).expect("first request");
            gate.recv_timeout(WAIT).expect("release first request");
            match reply {
                FirstReply::Success => answer(&mut first, ANSWER),
                FirstReply::Cancelled => {}
                FirstReply::Retry => {
                    write!(first, "HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nRetry-After: 30\r\nConnection: close\r\n\r\n").expect("retry response");
                    first.flush().expect("flush retry");
                    sender
                        .send(json!({"retry_sent":true}))
                        .expect("retry notification");
                }
                FirstReply::Failure => {
                    write!(first, "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").expect("failure");
                    first.flush().expect("flush failure");
                }
            }
            drop(first);
            for _ in 0..subsequent_turns {
                let mut stream = accept(&listener);
                sender.send(read_request(&stream)).expect("queued request");
                answer(&mut stream, ANSWER);
            }
        });
        Self {
            client: Client::new(&url),
            release,
            requests,
            server,
        }
    }

    fn start(&mut self) {
        self.client.send(&run("batch"));
        self.requests
            .recv_timeout(WAIT)
            .expect("provider started root");
    }
}

fn queue_request(kind: &str, id: &str) -> Value {
    json!({"type":kind, "request_id":id, "run_id":"batch", "prompt":id})
}

fn enqueue_and_wait(client: &mut Client, kind: &str, id: &str, messages: &mut Vec<Value>) {
    client.send(&queue_request(kind, id));
    loop {
        let message = client.next();
        let queued = message["event"]["event"] == "turn_queued" && message["request_id"] == id;
        messages.push(message);
        if queued {
            break;
        }
    }
    assert!(!messages
        .iter()
        .any(|m| m["event"]["event"] == "agent_settled"));
}

fn wait_for_response(client: &Client, id: &str, messages: &mut Vec<Value>) {
    loop {
        let message = client.next();
        let found = message["type"] == "response" && message["request_id"] == id;
        messages.push(message);
        if found {
            break;
        }
    }
}

fn response_order(messages: &[Value]) -> Vec<&str> {
    messages
        .iter()
        .filter(|m| m["type"] == "response")
        .map(|m| m["request_id"].as_str().expect("response id"))
        .collect()
}

fn assert_batch(messages: &[Value], executed: &[&str]) {
    for id in executed {
        for event in ["agent_start", "agent_end"] {
            assert_eq!(
                messages
                    .iter()
                    .filter(|m| m["request_id"] == *id && m["event"]["event"] == event)
                    .count(),
                1,
                "{id}: {event}"
            );
        }
        assert_eq!(
            messages
                .iter()
                .filter(|m| m["request_id"] == *id && m["type"] == "response")
                .count(),
            1
        );
    }
    let settled: Vec<_> = messages
        .iter()
        .filter(|m| m["event"]["event"] == "agent_settled")
        .collect();
    assert_eq!(settled.len(), 1, "one settlement per batch");
    assert_eq!(settled[0]["request_id"], "req-batch");
    assert_eq!(
        messages.last().expect("last")["event"]["event"],
        "agent_settled"
    );
}

#[test]
fn queued_steering_is_fifo_before_follow_up_and_settles_only_after_all_turns() {
    let mut fixture = QueueFixture::new(FirstReply::Success, 3);
    fixture.start();
    let mut messages = Vec::new();
    enqueue_and_wait(&mut fixture.client, "follow_up", "later", &mut messages);
    enqueue_and_wait(&mut fixture.client, "steering", "now", &mut messages);
    enqueue_and_wait(&mut fixture.client, "steering", "next", &mut messages);
    fixture.release.send(()).expect("release");
    messages.extend(fixture.client.settled("batch"));
    assert_eq!(
        response_order(&messages),
        ["req-batch", "now", "next", "later"]
    );
    assert_batch(&messages, &["req-batch", "now", "next", "later"]);
    for (index, expected) in ["now", "next", "later"].iter().enumerate() {
        let request = fixture
            .requests
            .recv_timeout(WAIT)
            .expect("queued HTTP request");
        let users: Vec<_> = request["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .filter(|m| m["role"] == "user")
            .collect();
        assert_eq!(users.len(), index + 2, "shared conversation is retained");
        assert_eq!(
            users.last().expect("latest user")["content"][0]["text"],
            *expected
        );
    }
    fixture.client.finish(true);
    fixture.server.join().expect("server");
}

#[test]
fn cancellation_during_retry_does_not_settle_before_queued_follow_up() {
    let mut fixture = QueueFixture::new(FirstReply::Retry, 1);
    fixture.start();
    fixture.release.send(()).expect("release retry");
    assert_eq!(
        fixture.requests.recv_timeout(WAIT).expect("retry issued")["retry_sent"],
        true
    );
    let mut messages = Vec::new();
    enqueue_and_wait(
        &mut fixture.client,
        "follow_up",
        "after-retry",
        &mut messages,
    );
    fixture.client.send(&cancel("stop-retry", "batch"));
    messages.extend(fixture.client.settled("batch"));
    assert_batch(&messages, &["req-batch", "after-retry"]);
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "req-batch" && m["error"]["code"] == "cancelled"));
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "after-retry" && m["ok"] == true));
    fixture.client.finish(true);
    fixture.server.join().expect("server");
}

#[test]
fn cancel_preserves_pending_turns_with_fresh_tokens_and_eof_drains_batch() {
    let mut fixture = QueueFixture::new(FirstReply::Cancelled, 2);
    fixture.start();
    let mut messages = Vec::new();
    enqueue_and_wait(&mut fixture.client, "follow_up", "one", &mut messages);
    enqueue_and_wait(&mut fixture.client, "follow_up", "two", &mut messages);
    fixture.client.send(&cancel("stop-current", "batch"));
    wait_for_response(&fixture.client, "stop-current", &mut messages);
    fixture.client.input.take();
    fixture.release.send(()).expect("release");
    messages.extend(fixture.client.settled("batch"));
    assert_batch(&messages, &["req-batch", "one", "two"]);
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "req-batch" && m["error"]["code"] == "cancelled"));
    for id in ["one", "two"] {
        assert!(messages
            .iter()
            .any(|m| m["type"] == "response" && m["request_id"] == id && m["ok"] == true));
    }
    fixture.client.finish(true);
    fixture.server.join().expect("server");
}

#[test]
fn interrupt_resolves_discarded_requests_and_host_can_be_reused() {
    let mut fixture = QueueFixture::new(FirstReply::Cancelled, 1);
    fixture.start();
    let mut messages = Vec::new();
    enqueue_and_wait(&mut fixture.client, "follow_up", "discard-f", &mut messages);
    enqueue_and_wait(&mut fixture.client, "steering", "discard-s", &mut messages);
    fixture
        .client
        .send(&json!({"type":"interrupt", "request_id":"abort", "run_id":"batch"}));
    wait_for_response(&fixture.client, "abort", &mut messages);
    fixture.release.send(()).expect("release");
    messages.extend(fixture.client.settled("batch"));
    assert_batch(&messages, &["req-batch"]);
    for id in ["discard-f", "discard-s"] {
        assert_eq!(
            messages
                .iter()
                .filter(|m| m["request_id"] == id && m["error"]["code"] == "interrupted")
                .count(),
            1
        );
        assert!(!messages
            .iter()
            .any(|m| m["request_id"] == id && m["event"]["event"] == "agent_start"));
    }
    fixture.client.send(&run("reuse"));
    assert_lifecycle(&fixture.client.settled("reuse"), "reuse", true);
    fixture.client.finish(true);
    fixture.server.join().expect("server");
}

#[test]
fn queue_limits_and_wrong_run_ids_do_not_mutate_accepted_work() {
    let mut fixture = QueueFixture::new(FirstReply::Cancelled, 0);
    fixture.client.send(&queue_request("follow_up", "idle"));
    assert_eq!(fixture.client.next()["error"]["code"], "run_not_active");
    fixture.start();
    let mut messages = Vec::new();
    for index in 0..64 {
        enqueue_and_wait(
            &mut fixture.client,
            "follow_up",
            &format!("q-{index}"),
            &mut messages,
        );
    }
    fixture.client.send(&queue_request("steering", "overflow"));
    assert_eq!(fixture.client.next()["error"]["code"], "queue_full");
    fixture
        .client
        .send(&json!({"type":"steering", "request_id":"wrong", "run_id":"absent", "prompt":"bad"}));
    assert_eq!(fixture.client.next()["error"]["code"], "run_not_active");
    fixture
        .client
        .send(&json!({"type":"interrupt", "request_id":"wrong-stop", "run_id":"absent"}));
    assert_eq!(fixture.client.next()["error"]["code"], "cancel_not_active");
    fixture
        .client
        .send(&json!({"type":"interrupt", "request_id":"abort", "run_id":"batch"}));
    wait_for_response(&fixture.client, "abort", &mut messages);
    fixture.release.send(()).expect("release");
    messages.extend(fixture.client.settled("batch"));
    assert_eq!(
        messages
            .iter()
            .filter(|m| m["error"]["code"] == "interrupted")
            .count(),
        64
    );
    assert_batch(&messages, &["req-batch"]);
    fixture.client.finish(true);
    fixture.server.join().expect("server");
}

#[test]
fn malformed_input_aborts_pending_turns_instead_of_executing_them() {
    let mut fixture = QueueFixture::new(FirstReply::Cancelled, 0);
    fixture.start();
    let mut messages = Vec::new();
    enqueue_and_wait(&mut fixture.client, "follow_up", "never-run", &mut messages);
    let input = fixture.client.input.as_mut().expect("stdin");
    writeln!(input, "not json").expect("malformed line");
    input.flush().expect("flush");
    wait_for_response(&fixture.client, "never-run", &mut messages);
    fixture.release.send(()).expect("release");
    messages.extend(fixture.client.settled("batch"));
    assert_batch(&messages, &["req-batch"]);
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "never-run" && m["error"]["code"] == "input_error"));
    fixture.client.finish(false);
    fixture.server.join().expect("server");
}

#[test]
fn queued_turn_after_tool_cancellation_has_complete_tool_results_without_late_side_effects() {
    #[cfg(windows)]
    let _guard = shell_test_lock();
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let mut client = Client::with_permission(&url, "danger-full-access");
    let marker = client
        .dir
        .join("started")
        .to_string_lossy()
        .replace('\\', "/");
    let command = if cfg!(windows) {
        format!("powershell.exe -NoProfile -NonInteractive -Command 'Set-Content -LiteralPath \"{marker}\" -Value ready; Start-Sleep -Seconds 30'")
    } else {
        format!("printf ready > '{marker}'; sleep 30 & wait")
    };
    let calls = [
        json!({"type":"tool_use", "id":"call-one", "name":"bash", "input":{"command":command,"timeout":30000}}),
        json!({"type":"tool_use", "id":"call-two", "name":"write_file", "input":{"path":"must-not-exist","content":"unsafe late write"}}),
    ];
    let mut body = String::new();
    for (index, block) in calls.into_iter().enumerate() {
        write!(
            body,
            "event: content_block_start\ndata: {}\n\nevent: content_block_stop\ndata: {}\n\n",
            json!({"type":"content_block_start","index":index,"content_block":block}),
            json!({"type":"content_block_stop","index":index})
        )
        .expect("SSE body");
    }
    body.push_str("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
    let server = std::thread::spawn(move || {
        let mut first = accept(&listener);
        read_request(&first);
        answer(&mut first, &body);
        drop(first);
        let mut next = accept(&listener);
        let request = read_request(&next);
        let results: Vec<_> = request["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .flat_map(|m| m["content"].as_array().expect("content"))
            .filter(|b| b["type"] == "tool_result")
            .map(|b| b["tool_use_id"].as_str().expect("tool id"))
            .collect();
        assert_eq!(results, ["call-one", "call-two"]);
        answer(&mut next, ANSWER);
    });
    client.send(&run("batch"));
    let deadline = Instant::now() + WAIT;
    while !client.dir.join("started").exists() {
        assert!(Instant::now() < deadline, "tool must actually start");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut messages = Vec::new();
    enqueue_and_wait(&mut client, "follow_up", "after-tool", &mut messages);
    client.send(&cancel("stop-tool", "batch"));
    messages.extend(client.settled("batch"));
    assert_batch(&messages, &["req-batch", "after-tool"]);
    for id in ["call-one", "call-two"] {
        assert!(messages.iter().any(|m| m["event"]["event"] == "tool_end"
            && m["event"]["call_id"] == id
            && m["event"]["cancelled"] == true));
    }
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "after-tool" && m["ok"] == true));
    assert!(!client.dir.join("must-not-exist").exists());
    client.finish(true);
    server.join().expect("server");
}

#[test]
fn provider_failure_does_not_emit_settled_before_pending_turns() {
    let mut fixture = QueueFixture::new(FirstReply::Failure, 1);
    fixture.start();
    let mut messages = Vec::new();
    enqueue_and_wait(&mut fixture.client, "follow_up", "recover", &mut messages);
    fixture.release.send(()).expect("release");
    messages.extend(fixture.client.settled("batch"));
    assert_batch(&messages, &["req-batch", "recover"]);
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "req-batch" && m["error"]["code"] == "agent_error"));
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "recover" && m["ok"] == true));
    fixture.client.finish(true);
    fixture.server.join().expect("server");
}
