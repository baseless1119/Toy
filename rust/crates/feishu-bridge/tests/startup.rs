use std::fs;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

struct Home(std::path::PathBuf);
impl Home {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "toy-feishu-startup-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(path.join(".toy")).unwrap();
        Self(path)
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rejects_before_api_or_session_setup(config: &Value, diagnostic: &str) {
    let home = Home::new();
    fs::write(home.0.join(".toy/feishu.json"), config.to_string()).unwrap();
    // No GUI/API configuration: validation must fail BEFORE consulting it.
    let stderr = home.0.join("stderr.log");
    let mut child = Command::new(env!("CARGO_BIN_EXE_feishu-bridge"))
        .env("HOME", &home.0)
        .env("USERPROFILE", &home.0)
        .current_dir(&home.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(fs::File::create(&stderr).unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("startup rejection exceeded 10 seconds");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(1));
    let output = fs::read_to_string(stderr).unwrap();
    assert!(output.contains(diagnostic), "{output}");
    assert!(!output.contains("gui.json"), "{output}");
    assert!(!home.0.join(".toy/feishu_sessions.json").exists());
    assert!(!home.0.join(".toy/sessions").exists());
}

#[test]
fn legacy_config_cannot_start_with_implicit_full_access() {
    rejects_before_api_or_session_setup(
        &json!({"app_id":"fixture","app_secret":"fixture","allow_open_ids":["ou_fixture"]}),
        "allow_danger_full_access",
    );
}

#[test]
fn empty_allowlist_cannot_start_even_with_full_access_acknowledged() {
    rejects_before_api_or_session_setup(
        &json!({"app_id":"fixture","app_secret":"fixture","allow_open_ids":[],"allow_danger_full_access":true}),
        "allow_open_ids",
    );
}

#[test]
fn mixed_valid_and_blank_ids_do_not_authorize_startup() {
    rejects_before_api_or_session_setup(
        &json!({"app_id":"fixture","app_secret":"fixture","allow_open_ids":["ou_fixture"," "],"allow_danger_full_access":true}),
        "allow_open_ids",
    );
}
