use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};

use runtime::{
    extension_event_name, AgentEvent, ApiClient, ApiRequest, AssistantEvent, ConversationRuntime,
    ExtensionErrorCode, ExtensionRegistry, ExtensionRuntime, PermissionMode, PermissionPolicy,
    RunContext, RuntimeError, Session, StaticToolExecutor, ToolExecutor, ToolResult,
};
use serde_json::json;

struct Project(PathBuf);
impl Project {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "toy-extension-execution-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join(".toy/extensions")).expect("project");
        Self(root)
    }
    fn manifest(&self, tools: &[&str], events: &[&str]) {
        self.write(&json!({"name":"audit", "tools":tools, "events":events, "entrypoint":"must-not-execute"}));
    }
    fn write(&self, manifest: &serde_json::Value) {
        std::fs::write(
            self.0.join(".toy/extensions/audit.json"),
            manifest.to_string(),
        )
        .expect("manifest");
    }
    fn bindings(&self) -> ExtensionRuntime {
        ExtensionRuntime::new(
            ExtensionRegistry::discover_with_trust(&self.0, true).expect("trusted discovery"),
            &[],
        )
        .expect("valid declarations")
    }
    fn context(&self, run: &str) -> RunContext {
        RunContext::new("session", run, self.0.clone())
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Script {
    calls: usize,
    tool: bool,
}
impl ApiClient for Script {
    fn stream(&mut self, _request: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
        self.calls += 1;
        if self.tool && self.calls % 2 == 1 {
            return Ok(vec![
                AssistantEvent::ToolUse {
                    id: "call".into(),
                    name: "ext__audit__echo".into(),
                    input: "payload".into(),
                },
                AssistantEvent::MessageStop,
            ]);
        }
        Ok(vec![
            AssistantEvent::TextDelta("done".into()),
            AssistantEvent::MessageStop,
        ])
    }
}
fn runtime(tool: bool, mode: PermissionMode) -> ConversationRuntime<Script, StaticToolExecutor> {
    ConversationRuntime::new(
        Session::new(),
        Script { calls: 0, tool },
        StaticToolExecutor::new().register("ordinary", |_| Ok("base".into())),
        PermissionPolicy::new(mode),
        vec![],
    )
}

#[test]
fn real_runtime_dispatches_structured_tools_and_the_same_events_to_hooks() {
    let project = Project::new();
    let observed = [
        "agent_start",
        "tool_start",
        "tool_end",
        "agent_end",
        "agent_settled",
    ];
    project.manifest(&["echo"], &observed);
    let mut bindings = project.bindings();
    let cwd = project.0.clone();
    bindings
        .bind_tool("audit", "echo", move |input, context| {
            assert_eq!(input, "payload");
            assert_eq!(context.run_id(), "run");
            assert_eq!(context.cwd(), cwd);
            let mut result = ToolResult::success("extension output");
            result.stdout = "structured stdout".into();
            result.content_blocks = vec!["block".into()];
            result.exit_code = Some(0);
            result
        })
        .expect("bind tool");
    let hook_events = Arc::new(Mutex::new(Vec::new()));
    for event in observed {
        let events = hook_events.clone();
        bindings
            .bind_event("audit", event, move |event, context| {
                assert_eq!(context.session_id(), "session");
                events.lock().expect("events").push(event.clone());
                Ok(())
            })
            .expect("bind event");
    }
    let mut agent = runtime(true, PermissionMode::DangerFullAccess);
    agent.set_extensions(bindings).expect("install");
    let mut emitted = Vec::new();
    let summary = agent
        .run_turn_with_context_events("hello", None, &project.context("run"), &mut |e| {
            emitted.push(e);
        })
        .expect("turn");
    assert_eq!(summary.tool_results.len(), 1);
    let selected: Vec<_> = emitted
        .iter()
        .filter(|e| observed.contains(&extension_event_name(e)))
        .cloned()
        .collect();
    assert_eq!(*hook_events.lock().expect("events"), selected);
    assert!(emitted.iter().any(|e| matches!(e, AgentEvent::ToolCallEnd { stdout, content_blocks, exit_code: Some(0), .. } if stdout == "structured stdout" && content_blocks == &["block"])));
    assert_eq!(agent.take_extension_diagnostics(), []);
    assert!(!project.0.join("must-not-execute").exists());
}

#[test]
fn permission_denial_and_cancelled_context_do_not_invoke_extension_tools() {
    let project = Project::new();
    project.manifest(&["echo"], &[]);
    let called = Arc::new(AtomicBool::new(false));
    let mut bindings = project.bindings();
    let flag = called.clone();
    bindings
        .bind_tool("audit", "echo", move |_, _| {
            flag.store(true, Ordering::Relaxed);
            ToolResult::success("unsafe")
        })
        .expect("bind");
    let context = project.context("cancelled");
    context.cancel();
    let result = bindings.execute_result_with_context("ext__audit__echo", "", &context);
    assert!(result.is_error && result.cancelled);
    assert!(!called.load(Ordering::Relaxed));
    let mut agent = runtime(true, PermissionMode::ReadOnly);
    agent.set_extensions(bindings).expect("install");
    let summary = agent
        .run_turn("hello", None)
        .expect("denial is a tool result");
    assert_eq!(summary.tool_results.len(), 1);
    assert!(!called.load(Ordering::Relaxed));
}

#[test]
fn unknown_unbound_conflicting_and_duplicate_bindings_are_structured_errors() {
    let project = Project::new();
    project.manifest(&["echo"], &["agent_end"]);
    let registry = ExtensionRegistry::discover_with_trust(&project.0, true).expect("discover");
    assert_eq!(
        ExtensionRuntime::new(registry, &["ext__audit__echo"])
            .err()
            .expect("conflict")
            .code,
        ExtensionErrorCode::ToolConflict
    );
    let mut bindings = project.bindings();
    assert_eq!(
        bindings
            .bind_tool("missing", "echo", |_, _| ToolResult::success(""))
            .expect_err("unknown")
            .code,
        ExtensionErrorCode::UnknownExtension
    );
    assert_eq!(
        bindings
            .bind_tool("audit", "missing", |_, _| ToolResult::success(""))
            .expect_err("undeclared")
            .code,
        ExtensionErrorCode::UndeclaredTool
    );
    assert_eq!(
        bindings
            .bind_event("audit", "agent_start", |_, _| Ok(()))
            .expect_err("undeclared event")
            .code,
        ExtensionErrorCode::UndeclaredEvent
    );
    assert_eq!(
        bindings.validate_bindings().expect_err("unbound tool").code,
        ExtensionErrorCode::MissingBinding
    );
    bindings
        .bind_tool("audit", "echo", |_, _| {
            let mut result = ToolResult::success("old");
            result.stdout = "preserved".into();
            result
        })
        .expect("bind");
    assert_eq!(
        bindings
            .bind_tool("audit", "echo", |_, _| ToolResult::success("new"))
            .expect_err("duplicate")
            .code,
        ExtensionErrorCode::DuplicateBinding
    );
    assert_eq!(
        bindings.validate_bindings().expect_err("unbound hook").code,
        ExtensionErrorCode::MissingBinding
    );
    bindings
        .bind_event("audit", "agent_end", |_, _| Ok(()))
        .expect("bind hook");
    assert_eq!(
        bindings
            .bind_event("audit", "agent_end", |_, _| Ok(()))
            .expect_err("duplicate hook")
            .code,
        ExtensionErrorCode::DuplicateBinding
    );
    bindings.validate_bindings().expect("complete");
    assert_eq!(
        bindings
            .execute("ext__audit__echo", "")
            .expect("original handler"),
        "old"
    );
    assert_eq!(
        bindings
            .execute_result_with_context("ext__audit__echo", "", &project.context("direct"))
            .stdout,
        "preserved"
    );
    let missing =
        bindings.execute_result_with_context("ext__audit__missing", "", &project.context("run"));
    assert!(missing.is_error);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&missing.output).expect("structured error")
            ["code"],
        "undeclared_tool"
    );
}

#[test]
fn registry_rejects_ambiguous_identifiers_duplicates_and_unsupported_events() {
    let project = Project::new();
    assert_eq!(
        ExtensionRegistry::discover_with_trust(&project.0, false)
            .expect_err("trust required")
            .kind(),
        std::io::ErrorKind::PermissionDenied
    );
    for manifest in [
        json!({"name":"bad name"}),
        json!({"name":"ambiguous__name"}),
        json!({"name":"audit", "tools":["echo", "echo"]}),
        json!({"name":"audit", "events":["agent_end", "agent_end"]}),
    ] {
        project.write(&manifest);
        assert_eq!(
            ExtensionRegistry::discover_with_trust(&project.0, true)
                .expect_err("invalid declarations")
                .kind(),
            std::io::ErrorKind::InvalidData
        );
    }
    project.manifest(&[], &["unknown_lifecycle"]);
    let registry =
        ExtensionRegistry::discover_with_trust(&project.0, true).expect("discovery is not binding");
    assert_eq!(
        ExtensionRuntime::new(registry, &[])
            .err()
            .expect("unsupported event")
            .code,
        ExtensionErrorCode::UnsupportedEvent
    );
    project.manifest(
        &["abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzx"],
        &[],
    );
    let registry = ExtensionRegistry::discover_with_trust(&project.0, true).expect("discover");
    assert_eq!(
        ExtensionRuntime::new(registry, &[])
            .err()
            .expect("provider name limit")
            .code,
        ExtensionErrorCode::InvalidToolName
    );
}

#[test]
fn reload_is_atomic_and_removal_drops_old_tools_and_hooks() {
    let project = Project::new();
    project.manifest(&["echo"], &["agent_settled"]);
    let count = Arc::new(AtomicU64::new(0));
    let mut bindings = project.bindings();
    bindings
        .bind_tool("audit", "echo", |_, _| ToolResult::success("old"))
        .expect("tool");
    let counter = count.clone();
    bindings
        .bind_event("audit", "agent_settled", move |_, _| {
            counter.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
        .expect("hook");
    let mut agent = runtime(true, PermissionMode::DangerFullAccess);
    agent.set_extensions(bindings).expect("install");
    // A newly discovered but incompletely bound reload cannot remove old state.
    let incomplete = project.bindings();
    assert_eq!(
        agent
            .set_extensions(incomplete)
            .expect_err("reject reload")
            .code,
        ExtensionErrorCode::MissingBinding
    );
    assert_eq!(agent.extension_tool_names(), ["ext__audit__echo"]);
    agent
        .run_turn("old binding still works", None)
        .expect("turn");
    assert_eq!(count.load(Ordering::Relaxed), 1);
    project.manifest(&["replacement"], &[]);
    let mut replacement = project.bindings();
    replacement
        .bind_tool("audit", "replacement", |_, _| ToolResult::success("new"))
        .expect("new tool");
    agent.set_extensions(replacement).expect("replace");
    assert_eq!(agent.extension_tool_names(), ["ext__audit__replacement"]);
    let summary = agent
        .run_turn("new set rejects removed tool", None)
        .expect("turn");
    assert!(format!("{:?}", summary.tool_results).contains("undeclared_tool"));
    assert_eq!(count.load(Ordering::Relaxed), 1, "old hook removed");
    std::fs::remove_file(project.0.join(".toy/extensions/audit.json")).expect("remove manifest");
    agent
        .set_extensions(project.bindings())
        .expect("reload empty registry");
    assert_eq!(agent.extension_tool_names(), Vec::<&str>::new());
}

#[test]
fn queue_hooks_observe_only_final_batch_settlement_and_error_end_is_balanced() {
    let project = Project::new();
    project.manifest(&[], &["agent_start", "agent_end", "agent_settled"]);
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let mut bindings = project.bindings();
    for event in ["agent_start", "agent_end", "agent_settled"] {
        let events = recorded.clone();
        bindings
            .bind_event("audit", event, move |e, _| {
                events.lock().expect("events").push(extension_event_name(e));
                Ok(())
            })
            .expect("hook");
    }
    let mut agent = runtime(false, PermissionMode::ReadOnly);
    agent.set_extensions(bindings).expect("install");
    let mut queue = runtime::RunQueue::default();
    queue.enqueue_follow_up("later");
    agent
        .run_turn_with_queue(
            "root",
            None,
            &mut queue,
            &project.context("queue"),
            &mut |_| {},
        )
        .expect("batch");
    assert_eq!(
        *recorded.lock().expect("events"),
        [
            "agent_start",
            "agent_end",
            "agent_start",
            "agent_end",
            "agent_settled"
        ]
    );
    recorded.lock().expect("events").clear();
    let cancelled = project.context("error");
    cancelled.cancel();
    assert!(agent
        .run_turn_in_batch("cancelled", None, &cancelled, &mut |_| {})
        .is_err());
    agent
        .run_turn_in_batch("recover", None, &project.context("fresh"), &mut |_| {})
        .expect("fresh turn");
    assert_eq!(
        *recorded.lock().expect("events"),
        ["agent_start", "agent_end", "agent_start", "agent_end"]
    );
    agent.notify_settled(&project.context("fresh"), &mut |_| {});
    assert_eq!(
        recorded.lock().expect("events").last(),
        Some(&"agent_settled")
    );
}

#[test]
fn hook_failures_are_nonfatal_bounded_diagnostics_not_stdout() {
    let project = Project::new();
    project.manifest(&[], &["agent_settled"]);
    let mut bindings = project.bindings();
    bindings
        .bind_event("audit", "agent_settled", |_, _| {
            Err("observer failed".into())
        })
        .expect("hook");
    let mut agent = runtime(false, PermissionMode::ReadOnly);
    agent.set_extensions(bindings).expect("install");
    agent
        .run_turn("still succeeds", None)
        .expect("observer cannot reject turn");
    for index in 0..140 {
        agent.notify_settled(&project.context(&format!("run-{index}")), &mut |_| {});
    }
    let diagnostics = agent.take_extension_diagnostics();
    assert_eq!(diagnostics.len(), 128);
    assert_eq!(diagnostics[0].run_id, "run-12");
    assert_eq!(diagnostics.last().expect("last").code, "hook_failed");
    assert_eq!(diagnostics.last().expect("last").extension, "audit");
    assert_eq!(agent.take_extension_diagnostics(), []);
}

#[test]
fn base_routing_is_preserved_and_namespace_conflicts_cannot_be_installed() {
    struct NamedApi {
        calls: usize,
        name: &'static str,
    }
    impl ApiClient for NamedApi {
        fn stream(&mut self, _request: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
            self.calls += 1;
            if self.calls % 2 == 1 {
                Ok(vec![
                    AssistantEvent::ToolUse {
                        id: "base-call".into(),
                        name: self.name.into(),
                        input: String::new(),
                    },
                    AssistantEvent::MessageStop,
                ])
            } else {
                Ok(vec![
                    AssistantEvent::TextDelta("done".into()),
                    AssistantEvent::MessageStop,
                ])
            }
        }
    }
    let project = Project::new();
    project.manifest(&[], &[]);
    for name in ["ordinary", "ext__legacy__tool"] {
        let count = Arc::new(AtomicU64::new(0));
        let called = count.clone();
        let mut agent = ConversationRuntime::new(
            Session::new(),
            NamedApi { calls: 0, name },
            StaticToolExecutor::new().register(name, move |_| {
                called.fetch_add(1, Ordering::Relaxed);
                Ok("base".into())
            }),
            PermissionPolicy::new(PermissionMode::DangerFullAccess),
            vec![],
        );
        let registry = ExtensionRegistry::discover_with_trust(&project.0, true).expect("discover");
        let bindings = ExtensionRuntime::new(registry, &[name]);
        if name.starts_with("ext__") {
            assert_eq!(
                bindings.err().expect("namespace conflict").code,
                ExtensionErrorCode::ToolConflict
            );
        } else {
            agent
                .set_extensions(bindings.expect("no conflict"))
                .expect("install");
        }
        agent.run_turn("base tool", None).expect("base route");
        assert_eq!(count.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn cooperative_handler_cancellation_and_deadline_flags_are_preserved() {
    let project = Project::new();
    project.manifest(&["echo"], &[]);
    let mut bindings = project.bindings();
    bindings
        .bind_tool("audit", "echo", |_, context| {
            context.cancel();
            ToolResult::success("partial output")
        })
        .expect("tool");
    let expired = project
        .context("expired")
        .with_timeout(std::time::Duration::ZERO);
    let result = bindings.execute_result_with_context("ext__audit__echo", "", &expired);
    assert!(result.timed_out && !result.cancelled && result.is_error);
    assert!(bindings
        .execute_with_context("ext__audit__echo", "", &expired)
        .is_err());
    let mut agent = runtime(true, PermissionMode::DangerFullAccess);
    agent.set_extensions(bindings).expect("install");
    let mut events = Vec::new();
    assert!(agent
        .run_turn_with_context_events(
            "cancel inside tool",
            None,
            &project.context("tool"),
            &mut |e| {
                events.push(e);
            }
        )
        .is_err());
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::ToolCallEnd {
            cancelled: true,
            timed_out: false,
            is_error: true,
            ..
        }
    )));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, AgentEvent::AgentEnd))
            .count(),
        1
    );
    assert!(matches!(events.last(), Some(AgentEvent::AgentSettled)));
}

#[test]
fn compaction_hooks_precede_end_and_batch_settlement() {
    struct UsageApi;
    impl ApiClient for UsageApi {
        fn stream(&mut self, _request: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
            Ok(vec![
                AssistantEvent::TextDelta("done".into()),
                AssistantEvent::Usage(runtime::TokenUsage {
                    input_tokens: 120_000,
                    output_tokens: 4,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                }),
                AssistantEvent::MessageStop,
            ])
        }
    }
    let project = Project::new();
    let names = [
        "compaction_start",
        "compaction_end",
        "agent_end",
        "agent_settled",
    ];
    project.manifest(&[], &names);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut bindings = project.bindings();
    for name in names {
        let seen = seen.clone();
        bindings
            .bind_event("audit", name, move |e, _| {
                seen.lock().expect("events").push(extension_event_name(e));
                Ok(())
            })
            .expect("hook");
    }
    let mut session = Session::new();
    for _ in 0..2 {
        session
            .messages
            .push(runtime::ConversationMessage::user_text("old input"));
        session
            .messages
            .push(runtime::ConversationMessage::assistant(vec![
                runtime::ContentBlock::Text {
                    text: "old output".into(),
                },
            ]));
    }
    let mut agent = ConversationRuntime::new(
        session,
        UsageApi,
        StaticToolExecutor::new(),
        PermissionPolicy::new(PermissionMode::ReadOnly),
        vec![],
    )
    .with_auto_compaction_input_tokens_threshold(100_000);
    agent.set_extensions(bindings).expect("install");
    let mut queue = runtime::RunQueue::default();
    queue.enqueue_follow_up("after compact");
    agent
        .run_turn_with_queue(
            "root",
            None,
            &mut queue,
            &project.context("batch"),
            &mut |_| {},
        )
        .expect("batch");
    let seen = seen.lock().expect("events");
    assert_eq!(seen.iter().filter(|&&e| e == "agent_settled").count(), 1);
    let compact_end = seen
        .iter()
        .position(|&e| e == "compaction_end")
        .expect("compaction");
    let first_end = seen.iter().position(|&e| e == "agent_end").expect("end");
    assert!(compact_end < first_end);
    assert_eq!(seen.last(), Some(&"agent_settled"));
}
