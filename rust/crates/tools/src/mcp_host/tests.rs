use super::*;
use std::collections::BTreeSet;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};

struct Project(PathBuf);

impl Project {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "toy-mcp-host-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join(".toy")).unwrap();
        let project = Self(std::fs::canonicalize(root).unwrap());
        project.configure(label);
        project
    }

    fn configure(&self, label: &str) {
        let config = json!({
            "mcpServers": {
                "fixture": {
                    "command": std::env::current_exe().unwrap(),
                    "args": ["--exact", "mcp_host::tests::stdio_fixture", "--ignored", "--nocapture"],
                    "env": {"TOY_MCP_FIXTURE_LABEL": label}
                }
            }
        });
        std::fs::write(self.0.join(".toy/settings.json"), config.to_string()).unwrap();
    }

    fn load(&self, reload: bool) -> Result<McpHostHandle, String> {
        load_host(
            &self.0,
            reload,
            &ConfigLoader::new(&self.0, self.0.join("empty-home")),
        )
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let host = hosts().lock().unwrap().remove(&self.0);
        drop(host);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn call(host: &McpHostHandle) -> Value {
    serde_json::from_str(&host.execute("mcp__fixture__ping", "{}").unwrap().unwrap()).unwrap()
}

fn assert_project(value: &Value, project: &Project, label: &str) {
    assert_eq!(value["label"], label);
    assert_eq!(
        std::fs::canonicalize(value["cwd"].as_str().unwrap()).unwrap(),
        project.0
    );
}

#[test]
fn overlapping_tools_and_background_agents_stay_in_their_project() {
    let a = Project::new("A");
    let b = Project::new("B");
    let host_a = a.load(false).unwrap();
    let host_b = b.load(false).unwrap();
    assert!(Arc::ptr_eq(&initialize(&a.0).unwrap().0, &host_a.0));
    for (host, own, other) in [(&host_a, "A", "B"), (&host_b, "B", "A")] {
        let names = host
            .tool_definitions()
            .into_iter()
            .map(|tool| tool.name)
            .collect::<Vec<_>>();
        assert!(names.contains(&format!("mcp__fixture__only_{own}")));
        assert!(!names.contains(&format!("mcp__fixture__only_{other}")));
        assert!(host
            .execute(&format!("mcp__fixture__only_{other}"), "{}")
            .unwrap()
            .is_err());
    }
    assert_eq!(snapshot(&a.0).unwrap().root, a.0);
    assert_eq!(snapshot(&b.0).unwrap().root, b.0);

    // Exercise the GUI dispatcher and background executor on separate threads.
    let workers = [host_a.clone(), host_b.clone()].map(|host| {
        std::thread::spawn(move || {
            let backend = crate::AgentBackend::new(
                api::AnthropicClient::new("fixture"),
                "fixture".into(),
                128,
                runtime::PermissionMode::DangerFullAccess,
            )
            .with_mcp(Some(host.clone()));
            let mut agent = crate::SubagentToolExecutor::new(BTreeSet::new());
            agent.mcp = Some(host);
            let mut outputs = Vec::new();
            for _ in 0..3 {
                outputs.push(
                    serde_json::from_str::<Value>(
                        &crate::execute_tool_with_redteam_mode(
                            "mcp__fixture__ping",
                            &json!({}),
                            false,
                            Some(&backend),
                        )
                        .unwrap(),
                    )
                    .unwrap(),
                );
                outputs.push(
                    serde_json::from_str::<Value>(
                        &agent.execute("mcp__fixture__ping", "{}").unwrap(),
                    )
                    .unwrap(),
                );
            }
            outputs
        })
    });
    for (worker, (project, label)) in workers.into_iter().zip([(&a, "A"), (&b, "B")]) {
        for result in worker.join().unwrap() {
            assert_project(&result, project, label);
        }
    }
}

#[test]
fn reload_keeps_running_sessions_and_other_projects_bound() {
    let a = Project::new("A");
    let b = Project::new("B");
    let original = a.load(false).unwrap();
    let other = b.load(false).unwrap();
    a.configure("A2");
    let replacement = a.load(true).unwrap();
    assert_project(&call(&original), &a, "A");
    assert_project(&call(&replacement), &a, "A2");
    assert_project(&call(&other), &b, "B");
    assert!(Arc::ptr_eq(&initialize(&a.0).unwrap().0, &replacement.0));
    assert!(snapshot(&a.0)
        .unwrap()
        .tools
        .contains(&"mcp__fixture__only_A2".into()));
}

#[test]
fn initialization_failure_cannot_expose_another_projects_tools() {
    let a = Project::new("A");
    let b = Project::new("B");
    let original = a.load(false).unwrap();
    std::fs::write(
        b.0.join(".toy/settings.json"),
        json!({"mcpServers": {"fixture": {"command": "toy-missing-mcp-fixture-executable"}}})
            .to_string(),
    )
    .unwrap();
    assert!(b.load(false).is_err());
    assert!(snapshot(&b.0).is_none());
    assert!(crate::execute_tool_with_mcp("mcp__fixture__ping", &json!({}), None).is_err());
    assert_project(&call(&original), &a, "A");

    std::fs::write(a.0.join(".toy/settings.json"), "{broken").unwrap();
    assert!(a.load(true).is_err());
    assert_project(&call(&original), &a, "A");
}

#[test]
fn settings_snapshot_does_not_wait_for_project_discovery() {
    let a = Project::new("A");
    let b = Project::new("B");
    let host_a = a.load(false).unwrap();
    let host_b = b.load(false).unwrap();
    let slot = hosts().lock().unwrap().get(&a.0).unwrap().clone();
    let _loading = slot.lock().unwrap();
    assert!(snapshot(&a.0).is_none());
    assert!(snapshot(&b.0).is_some());
    assert_project(&call(&host_a), &a, "A");
    assert_project(&call(&host_b), &b, "B");
}

fn wait_for_call(project: &Project, tag: &str) {
    let started = std::time::Instant::now();
    while !project.0.join(format!("started-{tag}")).exists() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "MCP call never started"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn cancelling_a_running_agent_call_releases_the_host_without_the_cwd_lock() {
    let project = Project::new("cancel");
    let host = project.load(false).unwrap();
    let original = call(&host);
    let context = runtime::RunContext::new("session", "cancel", project.0.clone());
    // MCP must work while another project's built-in owns the cwd lock.
    let _cwd_guard = crate::project_execution_lock().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = {
        let host = host.clone();
        let context = context.clone();
        std::thread::spawn(move || {
            let mut agent = crate::SubagentToolExecutor::new(BTreeSet::new());
            agent.mcp = Some(host);
            tx.send(agent.execute_result_with_context(
                "mcp__fixture__ping",
                r#"{"tag":"cancel","block":true}"#,
                &context,
            ))
            .unwrap();
        })
    };
    wait_for_call(&project, "cancel");
    context.cancel();
    let result = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("cancel must not wait for server response");
    worker.join().unwrap();
    assert!(
        result.is_error && result.cancelled && !result.timed_out,
        "{result:?}"
    );
    assert!(result.output.contains("cancelled"));
    let replacement = call(&host);
    assert_ne!(original["pid"], replacement["pid"]);
    assert_project(&replacement, &project, "cancel");
}

#[test]
fn cancelling_an_executor_wait_does_not_interrupt_the_active_call() {
    let project = Project::new("queued");
    let host = project.load(false).unwrap();
    let original = call(&host);
    let running_context = runtime::RunContext::new("session", "running", project.0.clone());
    let active = {
        let host = host.clone();
        let context = running_context.clone();
        std::thread::spawn(move || {
            host.execute_with_context(
                "mcp__fixture__ping",
                r#"{"tag":"active","block":true}"#,
                &context,
            )
            .unwrap()
        })
    };
    wait_for_call(&project, "active");
    let waiting_context = runtime::RunContext::new("session", "waiting", project.0.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    let waiting = {
        let host = host.clone();
        let context = waiting_context.clone();
        std::thread::spawn(move || {
            tx.send(
                host.execute_with_context("mcp__fixture__ping", r#"{"tag":"queued"}"#, &context)
                    .unwrap(),
            )
            .unwrap();
        })
    };
    // Holding the active call open makes completion before cancellation a bug.
    assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
    waiting_context.cancel();
    let result = rx.recv_timeout(Duration::from_secs(3));
    // Always release the active fixture before asserting, even on regressions.
    std::fs::write(project.0.join("release-active"), b"release").unwrap();
    let active_result: Value = serde_json::from_str(&active.join().unwrap().unwrap()).unwrap();
    waiting.join().unwrap();
    assert!(result
        .expect("queued cancellation must not wait for the active call")
        .unwrap_err()
        .contains("cancelled"));
    assert!(!project.0.join("started-queued").exists());
    assert_eq!(original["pid"], active_result["pid"]);
    assert_eq!(original["pid"], call(&host)["pid"]);
}

#[test]
fn deadlines_restart_only_the_interrupted_server() {
    let project = Project::new("timeout");
    let config_path = project.0.join(".toy/settings.json");
    let mut config: Value =
        serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    config["mcpServers"]["other"] = config["mcpServers"]["fixture"].clone();
    std::fs::write(&config_path, config.to_string()).unwrap();
    let host = project.load(false).unwrap();
    let original = call(&host);
    let other_before = host.execute("mcp__other__ping", "{}").unwrap().unwrap();
    let context = runtime::RunContext::new("session", "timeout", project.0.clone())
        .with_timeout(Duration::from_secs(2));
    let worker = {
        let host = host.clone();
        std::thread::spawn(move || {
            let mut agent = crate::SubagentToolExecutor::new(BTreeSet::new());
            agent.mcp = Some(host);
            agent.execute_result_with_context(
                "mcp__fixture__ping",
                r#"{"tag":"timeout","block":true}"#,
                &context,
            )
        })
    };
    wait_for_call(&project, "timeout");
    let result = worker.join().unwrap();
    assert!(
        result.is_error && result.timed_out && !result.cancelled,
        "{result:?}"
    );
    assert!(result.output.contains("timed out"));
    assert_ne!(original["pid"], call(&host)["pid"]);
    assert_eq!(
        other_before,
        host.execute("mcp__other__ping", "{}").unwrap().unwrap()
    );
}

#[test]
fn deadlines_also_cover_the_executor_queue() {
    let project = Project::new("queue-timeout");
    let host = project.load(false).unwrap();
    let original = call(&host);
    let (tx, rx) = std::sync::mpsc::channel();
    let guard = host.0.executor.lock().unwrap();
    let worker = {
        let host = host.clone();
        let context = runtime::RunContext::new("session", "queued", project.0.clone())
            .with_timeout(Duration::from_millis(100));
        std::thread::spawn(move || {
            tx.send(
                host.execute_with_context(
                    "mcp__fixture__ping",
                    r#"{"tag":"queue-timeout"}"#,
                    &context,
                )
                .unwrap(),
            )
            .unwrap();
        })
    };
    let result = rx.recv_timeout(Duration::from_secs(3));
    drop(guard);
    worker.join().unwrap();
    assert!(result
        .expect("deadline must apply while waiting for executor")
        .unwrap_err()
        .contains("timed out"));
    assert!(!project.0.join("started-queue-timeout").exists());
    assert_eq!(original["pid"], call(&host)["pid"]);
}

#[test]
fn cancelled_calls_never_reach_the_server() {
    let project = Project::new("pre-cancel");
    let host = project.load(false).unwrap();
    let original = call(&host);
    for timeout in [false, true] {
        let mut context = runtime::RunContext::new("session", "pre-cancel", project.0.clone());
        if timeout {
            context = context.with_timeout(Duration::ZERO);
        } else {
            context.cancel();
        }
        let error = host
            .execute_with_context("mcp__fixture__ping", r#"{"tag":"unexpected"}"#, &context)
            .unwrap()
            .unwrap_err();
        assert!(error.contains(if timeout { "timed out" } else { "cancelled" }));
    }
    assert!(!project.0.join("started-unexpected").exists());
    assert_eq!(original["pid"], call(&host)["pid"]);
}

/// The test binary doubles as a portable stdio server; no Python or shell is
/// required. The parent selects this ignored test explicitly in a subprocess.
#[test]
#[ignore = "MCP fixture subprocess"]
fn stdio_fixture() {
    let label = std::env::var("TOY_MCP_FIXTURE_LABEL").unwrap();
    let cwd = std::env::current_dir().unwrap();
    for line in std::io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let Some(id) = request.get("id") else {
            continue;
        };
        let result = match request["method"].as_str().unwrap() {
            "initialize" => json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "fixture", "version": "1"}
            }),
            "tools/list" => json!({"tools": [
                {"name": "ping", "description": label, "inputSchema": {"type": "object"}},
                {"name": format!("only_{label}"), "inputSchema": {"type": "object"}}
            ]}),
            "tools/call" => {
                let arguments = &request["params"]["arguments"];
                if let Some(tag) = arguments["tag"].as_str() {
                    std::fs::write(cwd.join(format!("started-{tag}")), b"started").unwrap();
                    if arguments["block"].as_bool() == Some(true) {
                        let started = std::time::Instant::now();
                        while !cwd.join(format!("release-{tag}")).exists() {
                            assert!(
                                started.elapsed() < Duration::from_secs(10),
                                "fixture release timeout"
                            );
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    }
                }
                json!({"content": [{
                    "type": "text",
                    "text": json!({"label": label, "cwd": cwd, "pid": std::process::id()}).to_string()
                }]})
            }
            method => panic!("unexpected method: {method}"),
        };
        println!("{}", json!({"jsonrpc": "2.0", "id": id, "result": result}));
        std::io::stdout().flush().unwrap();
    }
}
