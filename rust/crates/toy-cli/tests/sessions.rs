use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use runtime::{ContentBlock, ConversationMessage, Session, SessionEntryKind, SessionTree};

struct Project(PathBuf);
impl Project {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "toy-cli-state-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("project");
        Self(path)
    }
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_toy"));
        command
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env("ANTHROPIC_API_KEY", "test-api-key")
            .env_remove("ANTHROPIC_AUTH_TOKEN")
            .env_remove("TOY_TOKEN_FILE")
            .env_remove("TOY_VERIFY_COMMAND")
            .env_remove("TOY_AUTO_COMPACT_INPUT_TOKENS")
            .env("TOY_API_PROTOCOL", "anthropic")
            .env("ANTHROPIC_BASE_URL", "http://127.0.0.1:1");
        command
    }
    fn run(&self, args: &[&str], input: &str) -> Output {
        let mut child = self
            .command()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn CLI");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(input.as_bytes())
            .expect("input");
        child.wait_with_output().expect("CLI output")
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn run_repl_commands(project: &Project, args: &[&str], commands: &[&str]) -> Output {
    let mut child = project
        .command()
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("REPL");
    let mut input = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let stderr = child.stderr.take().expect("stderr");
    let (tx, rx) = std::sync::mpsc::channel();
    let stdout = std::thread::spawn(move || {
        let mut output = Vec::new();
        let mut reader = BufReader::new(stdout);
        loop {
            let mut line = Vec::new();
            if reader.read_until(b'\n', &mut line).expect("REPL output") == 0 {
                break;
            }
            if String::from_utf8_lossy(&line).contains("[command finished]") {
                let _ = tx.send(());
            }
            output.extend(line);
        }
        output
    });
    let stderr = std::thread::spawn(move || {
        let mut output = Vec::new();
        BufReader::new(stderr)
            .read_to_end(&mut output)
            .expect("REPL stderr");
        output
    });
    // Session/config commands are idle-only now. Await actual host completion,
    // rather than racing a burst of piped slash commands against a busy host.
    for command in commands {
        writeln!(input, "{command}").expect("command");
        input.flush().expect("flush command");
        rx.recv_timeout(Duration::from_secs(10))
            .expect("command completion");
    }
    drop(input);
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll REPL") {
            break status;
        }
        assert!(Instant::now() < deadline, "REPL did not exit on EOF");
        std::thread::sleep(Duration::from_millis(10));
    };
    Output {
        status,
        stdout: stdout.join().expect("stdout reader"),
        stderr: stderr.join().expect("stderr reader"),
    }
}

fn seed(path: &Path) -> (SessionTree, String, Vec<ConversationMessage>) {
    let mut session = Session::new();
    session.messages = vec![
        ConversationMessage::user_text("root"),
        ConversationMessage::assistant(vec![ContentBlock::ToolUse {
            id: "provider-tool-id".into(),
            name: "echo".into(),
            input: "{\"line\":\"a\\nb\"}".into(),
        }]),
        ConversationMessage::tool_result("provider-tool-id", "echo", "full tool output", false),
        ConversationMessage::assistant(vec![ContentBlock::Text {
            text: "answer".into(),
        }]),
    ];
    for _ in 0..4 {
        session
            .messages
            .push(ConversationMessage::user_text("question"));
        session
            .messages
            .push(ConversationMessage::assistant(vec![ContentBlock::Text {
                text: "answer".into(),
            }]));
    }
    let original = session.messages.clone();
    let mut tree = SessionTree::from_linear_session(&session);
    tree.record_model_change("fixture-start");
    let old_tip = tree.active_entry_id().expect("tip").to_owned();
    tree.append_system_event("unselected branch");
    tree.fork(&old_tip).expect("fork");
    tree.append_system_event("selected branch");
    runtime::save_session_state_to_path(path, &mut tree).expect("save fixture");
    (tree, old_tip, original)
}
fn success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn provider_response(
    successful: bool,
    block_store: Option<PathBuf>,
) -> (String, std::thread::JoinHandle<serde_json::Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("fixture listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "provider request deadline");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("accept: {error}"),
            }
        };
        // Windows inherits nonblocking mode from the listener.
        stream.set_nonblocking(false).expect("blocking connection");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("read deadline");
        let mut reader = BufReader::new(&stream);
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).expect("HTTP header"), 0);
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().expect("length");
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).expect("request body");
        let request = serde_json::from_slice(&body).expect("JSON request");
        if let Some(root) = block_store {
            let dir = runtime::sessions_dir(&root);
            std::fs::remove_dir_all(&dir).expect("remove empty store");
            std::fs::write(&dir, "blocked").expect("block persistence after provider request");
        }
        if successful {
            let body = concat!("event: content_block_start\n", "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"hello\"}}\n\n", "event: message_stop\n", "data: {\"type\":\"message_stop\"}\n\n");
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).expect("SSE response");
        } else {
            write!(
                stream,
                "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .expect("provider failure");
        }
        stream.flush().expect("response flush");
        request
    });
    (url, server)
}

#[test]
fn no_tools_omits_both_fields_and_honors_output_budget() {
    let project = Project::new();
    let (url, server) = provider_response(true, None);
    let output = project
        .command()
        .env("ANTHROPIC_BASE_URL", url)
        .env("TOY_MAX_TOKENS", "4096")
        .args(["--no-tools", "prompt", "hello"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let body = server.join().unwrap();
    assert!(body.get("tools").is_none());
    assert!(body.get("tool_choice").is_none());
    assert_eq!(body["max_tokens"], 4096);
}

#[test]
fn failed_text_and_json_turns_persist_the_runtime_state_before_returning_error() {
    for format in ["text", "json"] {
        let project = Project::new();
        let (url, server) = provider_response(false, None);
        let output = project
            .command()
            .env("ANTHROPIC_BASE_URL", url)
            .args([
                "--model",
                "fixture-start",
                "--output-format",
                format,
                "prompt",
                "question",
            ])
            .output()
            .expect("CLI failure");
        assert!(!output.status.success());
        assert_eq!(
            server.join().expect("fixture server")["model"],
            "fixture-start"
        );
        let sessions = runtime::list_sessions(&project.0).expect("sessions");
        assert_eq!(sessions.len(), 1);
        let (session, tree) = runtime::load_session_state(&project.0, &sessions[0].id)
            .expect("canonical failure state");
        assert_eq!(
            session.messages,
            vec![ConversationMessage::user_text("question")]
        );
        assert_eq!(tree.active_model(), Some("fixture-start"));
        if format == "json" {
            assert_eq!(output.stdout, Vec::<u8>::new());
        }
    }
}

#[test]
fn json_runtime_reconstruction_saves_canonical_output_without_duplicate_model_markers() {
    let project = Project::new();
    let (url, server) = provider_response(true, None);
    let output = project
        .command()
        .env("ANTHROPIC_BASE_URL", url)
        .args([
            "--model",
            "fixture-start",
            "--output-format",
            "json",
            "prompt",
            "question",
        ])
        .output()
        .expect("JSON CLI");
    success(&output);
    assert_eq!(server.join().expect("server")["model"], "fixture-start");
    let response: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("JSON-only stdout");
    assert_eq!(response["message"], "hello");
    let sessions = runtime::list_sessions(&project.0).expect("sessions");
    assert_eq!(sessions.len(), 1);
    let (session, tree) =
        runtime::load_session_state(&project.0, &sessions[0].id).expect("canonical state");
    assert_eq!(
        session.messages,
        vec![
            ConversationMessage::user_text("question"),
            ConversationMessage::assistant(vec![ContentBlock::Text {
                text: "hello".into()
            }])
        ]
    );
    assert_eq!(
        tree.active_branch()
            .iter()
            .filter(|entry| entry.kind == SessionEntryKind::ModelChange)
            .count(),
        1
    );
}

#[test]
fn jsonl_save_failure_is_a_structured_final_error_not_a_successful_agent_end() {
    let project = Project::new();
    let (url, server) = provider_response(true, Some(project.0.clone()));
    let mut child = project
        .command()
        .env("ANTHROPIC_BASE_URL", url)
        .args(["--model", "fixture-start", "jsonl"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("JSONL CLI");
    child.stdin.take().expect("stdin").write_all(b"{\"type\":\"run\",\"request_id\":\"save-failure\",\"run_id\":\"run\",\"prompt\":\"question\"}\n").expect("request");
    let output = child.wait_with_output().expect("JSONL output");
    success(&output);
    server.join().expect("server");
    let messages: Vec<serde_json::Value> = String::from_utf8(output.stdout)
        .expect("stdout")
        .lines()
        .map(|line| serde_json::from_str(line).expect("every stdout line is protocol JSON"))
        .collect();
    let final_responses: Vec<_> = messages
        .iter()
        .filter(|message| message["type"] == "response")
        .collect();
    assert_eq!(final_responses.len(), 1);
    assert_eq!(final_responses[0]["error"]["code"], "session_save_failed");
    assert_eq!(final_responses[0]["ok"], false);
    let ends: Vec<_> = messages
        .iter()
        .filter(|message| message["event"]["event"] == "agent_end")
        .collect();
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0]["event"]["ok"], false);
}

#[test]
fn offline_resume_compacts_external_tree_without_losing_other_branches() {
    let project = Project::new();
    let path = project.0.join("external.json");
    let (before, old_tip, original) = seed(&path);
    std::fs::remove_file(&path).expect("tree-only external session");
    let output = project.run(
        &[
            "--resume",
            path.to_str().expect("path"),
            "/compact",
            "/status",
        ],
        "",
    );
    success(&output);
    let (session, mut tree) = runtime::load_session_state_from_path(&path).expect("reload");
    assert_ne!(session.archived, Vec::<ConversationMessage>::new());
    assert!(tree.active_branch().len() > before.active_branch().len());
    assert!(before
        .branches()
        .iter()
        .all(|branch| tree.get(&branch.entry_id).is_some()));
    tree.fork(&old_tip).expect("old branch retained");
    assert_eq!(
        tree.restore_session().expect("old context").messages,
        original
    );
}

#[test]
fn offline_clear_is_a_revision_not_destruction_of_original_history() {
    let project = Project::new();
    let path = project.0.join("external.backup");
    let (_, old_tip, original) = seed(&path);
    let output = project.run(
        &["--resume", path.to_str().expect("path"), "/clear --confirm"],
        "",
    );
    success(&output);
    let (session, mut tree) = runtime::load_session_state_from_path(&path).expect("reload");
    assert_eq!(session.messages, Vec::<ConversationMessage>::new());
    assert!(tree
        .active_branch()
        .iter()
        .any(|entry| entry.kind == SessionEntryKind::ContextRevision));
    tree.fork(&old_tip).expect("original tip");
    assert_eq!(
        tree.restore_session().expect("original context").messages,
        original
    );
}

#[test]
fn interactive_resume_model_permission_and_compaction_keep_full_tree() {
    let project = Project::new();
    let path = runtime::sessions_dir(&project.0).join("seed.json");
    let (before, old_tip, original) = seed(&path);
    std::fs::remove_file(&path).expect("tree only");
    let output = run_repl_commands(
        &project,
        &["--model", "fixture-start"],
        &[
            "/resume seed",
            "/model fixture-other",
            "/permissions read-only",
            "/compact",
        ],
    );
    assert_eq!(
        output.stderr,
        Vec::<u8>::new(),
        "commands must not be rejected as busy"
    );
    success(&output);
    let (_, mut tree) = runtime::load_session_state_from_path(&path).expect("reload");
    assert_eq!(tree.active_model(), Some("fixture-other"));
    assert_eq!(
        tree.active_branch()
            .iter()
            .filter(|entry| entry.kind == SessionEntryKind::ModelChange
                && entry.content == "fixture-other")
            .count(),
        1
    );
    assert!(tree.active_branch().len() > before.active_branch().len());
    assert!(before
        .branches()
        .iter()
        .all(|branch| tree.get(&branch.entry_id).is_some()));
    tree.fork(&old_tip).expect("original branch");
    assert_eq!(
        tree.restore_session().expect("original history").messages,
        original
    );
}

#[test]
fn interactive_session_list_deduplicates_tree_files_and_includes_tree_only() {
    let project = Project::new();
    let path = runtime::sessions_dir(&project.0).join("seed.json");
    seed(&path);
    std::fs::remove_file(&path).expect("tree only");
    let output = project.run(&["--model", "fixture-start"], "/session list\n/exit\n");
    success(&output);
    let text = String::from_utf8(output.stdout).expect("stdout");
    assert!(text.contains("seed"));
    assert!(!text.contains("seed.tree"));
}

#[test]
fn malformed_authoritative_tree_never_falls_back_to_valid_export() {
    let project = Project::new();
    let path = project.0.join("external.json");
    seed(&path);
    std::fs::write(
        runtime::session_tree_path_for(&path).expect("sidecar"),
        "broken",
    )
    .expect("break tree");
    let output = project.run(&["--resume", path.to_str().expect("path"), "/clear"], "y\n");
    assert!(!output.status.success());
    assert!(
        Session::load_from_path(&path)
            .expect("export unchanged")
            .messages
            .len()
            > 1
    );
}
