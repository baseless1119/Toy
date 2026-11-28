mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use common::{bad_request_body, ok_body, read_log, temp_log_dir, TestServer};
use serde_json::json;

fn agent_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_agent"));
    for key in [
        "AGENT_API_KEY",
        "DEEPSEEK_API_KEY",
        "OPENAI_API_KEY",
        "AGENT_BASE_URL",
        "AGENT_MODEL",
        "AGENT_LOG_DIR",
        "AGENT_MAX_TOKENS",
    ] {
        command.env_remove(key);
    }
    command
}

fn log_dir_arg(dir: &Path) -> String {
    dir.to_string_lossy().into_owned()
}

#[test]
fn cli_single_turn_prints_content_and_writes_log() {
    let server = TestServer::start(vec![(200, ok_body("本地结果"))]);
    let log_dir = temp_log_dir();

    let output = agent_command()
        .args([
            "--api-key",
            "test-key",
            "--base-url",
            &server.base_url,
            "--log-dir",
            &log_dir_arg(&log_dir),
            "--model",
            "deepseek-chat",
            "你好",
        ])
        .output()
        .expect("run agent");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "本地结果");
    assert_eq!(output.stderr.len(), 0);
    assert_eq!(server.request_count(), 1);
    assert_eq!(server.path(0), "/chat/completions");

    let messages = server.messages(0);
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0]["role"], json!("system"));
    assert_eq!(messages[1], json!({"role": "user", "content": "你好"}));
    assert_eq!(
        messages[2],
        json!({"role": "assistant", "content": "可以，"})
    );

    let body = server.body(0);
    assert_eq!(body["model"], json!("deepseek-chat"));
    assert_eq!(body["max_tokens"], json!(1024));
    assert_eq!(body["stream"], json!(false));

    let entries = read_log(&log_dir);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["model"], json!("deepseek-chat"));
    assert_eq!(entries[0]["original_messages"].as_array().unwrap().len(), 1);

    server.handle.join().expect("server join");
}

#[test]
fn cli_fallback_returns_content_and_prints_note() {
    let server = TestServer::start(vec![
        (
            400,
            bad_request_body("last message role must be user, got assistant"),
        ),
        (200, ok_body("回退结果")),
    ]);
    let log_dir = temp_log_dir();

    let output = agent_command()
        .args([
            "--api-key",
            "test-key",
            "--base-url",
            &server.base_url,
            "--log-dir",
            &log_dir_arg(&log_dir),
            "--model",
            "gpt-4o",
            "你好",
        ])
        .output()
        .expect("run agent");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "回退结果");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("[guidance disabled for model=gpt-4o]"));
    assert!(stderr.contains("[note]"));
    assert_eq!(server.request_count(), 2);
    assert_eq!(server.messages(1).len(), 2);

    let entries = read_log(&log_dir);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["fallback"], json!(false));
    assert_eq!(entries[1]["fallback"], json!(true));
    assert_eq!(entries[1]["guidance_enabled"], json!(false));

    server.handle.join().expect("server join");
}

#[test]
fn cli_reads_prompt_from_stdin() {
    let server = TestServer::start(vec![(200, ok_body("stdin结果"))]);
    let log_dir = temp_log_dir();

    let mut child = agent_command()
        .args([
            "--api-key",
            "test-key",
            "--base-url",
            &server.base_url,
            "--log-dir",
            &log_dir_arg(&log_dir),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn agent");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all("来自 stdin".as_bytes())
        .expect("write stdin");

    let output = child.wait_with_output().expect("wait agent");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "stdin结果");
    assert_eq!(
        server.messages(0)[1],
        json!({"role": "user", "content": "来自 stdin"})
    );

    server.handle.join().expect("server join");
}

#[test]
fn cli_help_works_without_api_key() {
    let output = agent_command().arg("--help").output().expect("run help");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("用法: agent"));
    assert!(stdout.contains("--log-dir"));
    assert_eq!(output.stderr.len(), 0);
}

#[test]
fn cli_reports_missing_api_key() {
    let output = agent_command().arg("你好").output().expect("run agent");

    assert!(!output.status.success());
    assert_eq!(output.stdout.len(), 0);
    assert!(String::from_utf8_lossy(&output.stderr).contains("未配置 API key"));
}

#[test]
fn cli_rejects_missing_option_value() {
    let output = agent_command()
        .args(["--api-key", "test-key", "--model"])
        .output()
        .expect("run agent");

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--model 缺少参数值"));
}
