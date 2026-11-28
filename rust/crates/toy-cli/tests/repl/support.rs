use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const WAIT: Duration = Duration::from_secs(10);
pub struct Toy {
    child: Child,
    input: Option<ChildStdin>,
    lines: Receiver<String>,
    errors: Receiver<String>,
    pub dir: PathBuf,
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
}
fn lines<T: Read + Send + 'static>(stream: T) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stream).lines() {
            if tx.send(line.expect("read child line")).is_err() {
                break;
            }
        }
    });
    rx
}
impl Toy {
    pub fn new(url: &str) -> Self {
        Self::with_skills(url, &[], false, &[])
    }
    pub fn with_skills(url: &str, files: &[(&str, &str)], trusted: bool, extra: &[&str]) -> Self {
        Self::with_protocol(url, files, trusted, extra, "anthropic")
    }
    pub fn with_protocol(
        url: &str,
        files: &[(&str, &str)],
        trusted: bool,
        extra: &[&str],
        protocol: &str,
    ) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "toy-repl-wire-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for (path, contents) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        let roots = if trusted {
            std::env::join_paths([&dir]).unwrap()
        } else {
            std::ffi::OsString::new()
        };
        let mut child = Command::new(env!("CARGO_BIN_EXE_toy"))
            .args(["--permission-mode", "workspace-write"])
            .args(extra)
            .env(runtime::TRUSTED_SKILL_ROOTS_ENV, roots)
            .current_dir(&dir)
            .env("HOME", &dir)
            .env("USERPROFILE", &dir)
            .env("ANTHROPIC_API_KEY", "test-api-key")
            .env("ANTHROPIC_BASE_URL", url)
            .env("TOY_API_PROTOCOL", protocol)
            .env("TOY_PROCESS_TRACE", "0")
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env("no_proxy", "127.0.0.1,localhost")
            .env_remove("TOY_TOKEN_FILE")
            .env_remove("TOY_CA_CERT")
            .env_remove("ANTHROPIC_AUTH_TOKEN")
            .env_remove("TOY_VERIFY_COMMAND")
            .env_remove("TOY_AUTO_COMPACT_INPUT_TOKENS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        let stdout = lines(child.stdout.take().unwrap());
        let stderr = lines(child.stderr.take().unwrap());
        Self {
            child,
            input,
            lines: stdout,
            errors: stderr,
            dir,
            stdout: vec![],
            stderr: vec![],
        }
    }
    pub fn send(&mut self, text: &str) {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{text}").unwrap();
        input.flush().unwrap();
    }
    pub fn eof(&mut self) {
        self.input.take();
    }
    pub fn stdout_until(&mut self, needle: &str) {
        until(&self.lines, &mut self.stdout, needle);
    }
    pub fn stderr_until(&mut self, needle: &str) {
        until(&self.errors, &mut self.stderr, needle);
    }
    pub fn finish(&mut self) {
        self.eof();
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "child failed: {status}");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "REPL failed to exit within bounded deadline"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        drain(&self.lines, &mut self.stdout);
        drain(&self.errors, &mut self.stderr);
    }
    pub fn session(&self) -> runtime::Session {
        let list = runtime::list_sessions(&self.dir).unwrap();
        assert_eq!(list.len(), 1);
        let path = runtime::sessions_dir(&self.dir).join(format!("{}.json", list[0].id));
        let (session, tree) = runtime::load_session_state_from_path(&path).unwrap();
        assert_eq!(session.messages, tree.restore_session().unwrap().messages);
        session
    }
}
impl Drop for Toy {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if std::thread::panicking() {
            let _ = std::fs::write(self.dir.join("stdout.log"), self.stdout.join("\n"));
            let _ = std::fs::write(self.dir.join("stderr.log"), self.stderr.join("\n"));
            eprintln!("retained failed REPL fixture: {}", self.dir.display());
        } else {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}
fn until(rx: &Receiver<String>, seen: &mut Vec<String>, needle: &str) {
    let deadline = Instant::now() + WAIT;
    loop {
        let line = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|error| panic!("waiting for {needle:?}: {error}; seen={seen:?}"));
        let found = line.contains(needle);
        seen.push(line);
        if found {
            return;
        }
    }
}
fn drain(rx: &Receiver<String>, seen: &mut Vec<String>) {
    loop {
        match rx.recv_timeout(WAIT) {
            Ok(line) => seen.push(line),
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Err(error) => panic!("child output did not close: {error}"),
        }
    }
}
pub fn listener() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    (listener, url)
}
pub fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + WAIT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                stream.set_write_timeout(Some(WAIT)).unwrap();
                return stream;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(Instant::now() < deadline, "provider connection deadline");
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("accept: {error}"),
        }
    }
}
pub fn request(stream: &TcpStream) -> Value {
    stream.set_read_timeout(Some(WAIT)).unwrap();
    let mut reader = BufReader::new(stream);
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    serde_json::from_slice(&body).unwrap()
}
pub fn answer(stream: &mut TcpStream, body: &str) {
    write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    stream.flush().unwrap();
}
pub fn text(stream: &mut TcpStream, text: &str) {
    let body = format!(
        "data: {}\n\ndata: {{\"type\":\"message_stop\"}}\n\n",
        serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":text}})
    );
    answer(stream, &body);
}
pub fn tool(name: &str, id: &str, input: &Value) -> String {
    format!("data: {}\n\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\ndata: {{\"type\":\"message_stop\"}}\n\n",serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":id,"name":name,"input":input}}))
}
pub fn user_texts(session: &runtime::Session) -> Vec<String> {
    session
        .messages
        .iter()
        .filter(|m| m.role == runtime::MessageRole::User)
        .map(|m| {
            m.blocks
                .iter()
                .filter_map(|b| {
                    if let runtime::ContentBlock::Text { text } = b {
                        Some(text.as_str())
                    } else {
                        None
                    }
                })
                .collect()
        })
        .collect()
}
pub fn blocks(request: &Value) -> Vec<&Value> {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["content"].as_array().unwrap())
        .collect()
}
