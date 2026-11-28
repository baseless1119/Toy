#![allow(dead_code)]

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct CapturedRequest {
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: Value,
}

pub struct TestServer {
    pub base_url: String,
    captured: Arc<Mutex<Vec<CapturedRequest>>>,
    pub handle: JoinHandle<()>,
}

impl TestServer {
    pub fn start(responses: Vec<(u16, String)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let address = listener.local_addr().expect("local addr");
        let captured = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::clone(&captured);

        let handle = std::thread::spawn(move || {
            for (status, body) in responses {
                let (mut socket, _) = listener.accept().expect("accept request");
                let request = read_request(&mut socket);
                shared.lock().expect("captured lock").push(request);

                let reason = if status == 200 { "OK" } else { "Bad Request" };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket
                    .write_all(response.as_bytes())
                    .expect("write response");
            }
        });

        Self {
            base_url: format!("http://{address}"),
            captured,
            handle,
        }
    }

    pub fn request_count(&self) -> usize {
        self.captured.lock().expect("captured lock").len()
    }

    pub fn messages(&self, index: usize) -> Vec<Value> {
        self.captured.lock().expect("captured lock")[index].body["messages"]
            .as_array()
            .expect("messages array")
            .clone()
    }

    pub fn body(&self, index: usize) -> Value {
        self.captured.lock().expect("captured lock")[index]
            .body
            .clone()
    }

    pub fn path(&self, index: usize) -> String {
        self.captured.lock().expect("captured lock")[index]
            .path
            .clone()
    }

    pub fn header(&self, index: usize, name: &str) -> Option<String> {
        self.captured.lock().expect("captured lock")[index]
            .headers
            .get(&name.to_ascii_lowercase())
            .cloned()
    }
}

fn read_request(socket: &mut TcpStream) -> CapturedRequest {
    let mut buffer = Vec::new();
    let mut header_end = None;
    while header_end.is_none() {
        let mut chunk = [0_u8; 1024];
        let read = socket.read(&mut chunk).expect("read header");
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        header_end = buffer.windows(4).position(|window| window == b"\r\n\r\n");
    }
    let header_end = header_end.expect("request headers");
    let header_text = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let content_length = header_text
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .unwrap_or(0);

    let mut body = buffer[header_end + 4..].to_vec();
    while body.len() < content_length {
        let mut chunk = vec![0_u8; content_length - body.len()];
        let read = socket.read(&mut chunk).expect("read body");
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    let body = String::from_utf8(body).expect("utf8 request");

    let mut headers = HashMap::new();
    for line in header_text.lines().skip(1) {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let path = header_text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or_default()
        .to_string();

    CapturedRequest {
        path,
        headers,
        body: serde_json::from_str(&body).expect("request body should be json"),
    }
}

pub fn ok_body(content: &str) -> String {
    json!({
        "choices": [{"message": {"role": "assistant", "content": content}}]
    })
    .to_string()
}

pub fn bad_request_body(message: &str) -> String {
    json!({"error": {"message": message}}).to_string()
}

pub fn temp_log_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let sequence = TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "agent-test-{}-{nanos}-{sequence}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp log dir");
    dir
}

pub fn read_log(dir: &Path) -> Vec<Value> {
    let path = dir.join("requests.jsonl");
    let content = fs::read_to_string(path).expect("log file");
    content
        .lines()
        .map(|line| serde_json::from_str(line).expect("json log line"))
        .collect()
}
