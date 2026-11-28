use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};

use runtime::{
    load_or_migrate_session_tree, load_session, load_session_state, save_session,
    save_session_state, save_session_tree, session_tree_path, sessions_dir, ApiClient, ApiRequest,
    AssistantEvent, CompactionConfig, ContentBlock, ConversationMessage, ConversationRuntime,
    MessageRole, PermissionMode, PermissionPolicy, RunContext, RuntimeError, Session,
    SessionEntryKind, SessionTree, StaticToolExecutor, TokenUsage, ToolError, ToolExecutor,
};
use serde_json::json;

struct Project(PathBuf);
impl Project {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "toy-tree-runtime-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).expect("project");
        Self(path)
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type Requests = Arc<Mutex<Vec<ApiRequest>>>;
struct Script {
    steps: VecDeque<Result<Vec<AssistantEvent>, RuntimeError>>,
    requests: Requests,
}
impl ApiClient for Script {
    fn stream(&mut self, request: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
        self.requests.lock().expect("requests").push(request);
        self.steps.pop_front().expect("unexpected provider request")
    }
}
fn text(value: &str) -> Vec<AssistantEvent> {
    vec![
        AssistantEvent::TextDelta(value.into()),
        AssistantEvent::Usage(usage()),
        AssistantEvent::MessageStop,
    ]
}
fn usage() -> TokenUsage {
    TokenUsage {
        input_tokens: 17,
        output_tokens: 3,
        cache_creation_input_tokens: 2,
        cache_read_input_tokens: 5,
    }
}
fn runtime(
    steps: Vec<Vec<AssistantEvent>>,
) -> (ConversationRuntime<Script, StaticToolExecutor>, Requests) {
    scripted_runtime(steps.into_iter().map(Ok).collect())
}
fn scripted_runtime(
    steps: Vec<Result<Vec<AssistantEvent>, RuntimeError>>,
) -> (ConversationRuntime<Script, StaticToolExecutor>, Requests) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = ConversationRuntime::new(
        Session::new(),
        Script {
            steps: steps.into(),
            requests: requests.clone(),
        },
        StaticToolExecutor::new().register("echo", |input| Ok(format!("echo:{input}"))),
        PermissionPolicy::new(PermissionMode::DangerFullAccess),
        vec!["host policy".into()],
    )
    .with_auto_compaction_input_tokens_threshold(u32::MAX);
    (runtime, requests)
}
fn round_trip(tree: &SessionTree) -> SessionTree {
    SessionTree::from_json(&tree.to_json().expect("serialize tree")).expect("parse tree")
}
fn tool_events() -> Vec<AssistantEvent> {
    vec![
        AssistantEvent::TextDelta("calling".into()),
        AssistantEvent::ToolUse {
            id: "call-1".into(),
            name: "echo".into(),
            input: "{\"value\":\"line\\nquoted\"}".into(),
        },
        AssistantEvent::Usage(usage()),
        AssistantEvent::MessageStop,
    ]
}
fn compact_config() -> CompactionConfig {
    CompactionConfig {
        max_estimated_tokens: 0,
        preserve_recent_messages: 2,
        ..CompactionConfig::default()
    }
}

#[test]
fn real_turn_forks_and_resumes_without_leaking_the_other_branch() {
    let (mut agent, requests) = runtime(vec![text("old"), text("new"), text("continued")]);
    agent.run_turn("root", None).expect("old turn");
    let old_tip = agent
        .session_tree()
        .active_entry_id()
        .expect("tip")
        .to_owned();
    let old_session = agent.session().clone();
    agent.fork_session_tree("entry-1").expect("fork at user");
    assert_eq!(agent.session_tree().branches().len(), 2);
    agent.run_turn("alternative", None).expect("new branch");
    let new_tip = agent
        .session_tree()
        .active_entry_id()
        .expect("tip")
        .to_owned();
    let branched = round_trip(agent.session_tree());
    assert_eq!(branched.branches().len(), 2);
    agent.fork_session_tree(&old_tip).expect("old branch");
    assert_eq!(agent.session(), &old_session);
    assert_eq!(agent.usage().cumulative_usage(), usage());
    agent
        .run_turn("continue old", None)
        .expect("continue old branch");
    let captured = requests.lock().expect("requests");
    assert_eq!(captured[2].system_prompt, ["host policy"]);
    assert_eq!(&captured[2].messages[..2], old_session.messages);
    assert!(!captured[2]
        .messages
        .iter()
        .any(|message| message == &ConversationMessage::user_text("alternative")));
    drop(captured);
    agent
        .resume_session_tree(branched)
        .expect("restore whole tree");
    agent
        .fork_session_tree(&new_tip)
        .expect("new branch still available");
    assert_eq!(agent.session().messages.len(), 3);
    assert_eq!(
        agent.session(),
        &agent.session_tree().restore_session().expect("projection")
    );
}

#[test]
fn tool_payloads_usage_and_archives_round_trip_losslessly() {
    let (mut agent, _) = runtime(vec![tool_events(), text("done")]);
    agent.run_turn("echo", None).expect("tool turn");
    let original = agent.session().clone();
    let tree = round_trip(agent.session_tree());
    assert_eq!(tree.restore_session().expect("lossless restore"), original);
    let tool_entry = tree
        .active_branch()
        .into_iter()
        .find(|entry| entry.kind == SessionEntryKind::ToolResult)
        .expect("tool result")
        .entry_id
        .clone();
    let before = agent.session_tree().to_json().expect("before");
    assert!(agent.fork_session_tree("entry-2").is_err());
    assert!(agent.fork_session_tree("missing").is_err());
    assert_eq!(agent.session_tree().to_json().expect("after"), before);
    agent
        .fork_session_tree(&tool_entry)
        .expect("complete tool exchange is safe");
    assert_eq!(agent.session().messages.len(), 3);
    agent.resume_session_tree(tree).expect("resume");
    assert_eq!(agent.session(), &original);
    assert_eq!(agent.usage().turns(), 2);
    assert_eq!(agent.usage().cumulative_usage().input_tokens, 34);
}

#[test]
fn provider_failure_keeps_the_recorded_user_entry_and_can_resume() {
    let (mut agent, _) = scripted_runtime(vec![
        Err(RuntimeError::new("provider unavailable")),
        Ok(text("retry worked")),
    ]);
    assert!(agent.run_turn("first request", None).is_err());
    assert_eq!(agent.session_tree().active_branch().len(), 1);
    agent
        .resume_session_tree(round_trip(agent.session_tree()))
        .expect("resume failed turn");
    agent.run_turn("try again", None).expect("next turn");
    assert_eq!(
        agent.session().messages[0],
        ConversationMessage::user_text("first request")
    );
    assert_eq!(
        agent.session(),
        &agent.session_tree().restore_session().expect("projection")
    );
}

#[test]
fn already_cancelled_turn_records_only_user_and_uses_no_provider() {
    let project = Project::new();
    let (mut agent, requests) = runtime(vec![]);
    let context = RunContext::new("session", "cancelled", project.0.clone());
    context.cancel();
    assert!(agent
        .run_turn_with_context_events("cancelled input", None, &context, &mut |_| {})
        .is_err());
    assert!(requests.lock().expect("requests").is_empty());
    agent
        .resume_session_tree(round_trip(agent.session_tree()))
        .expect("resume cancelled turn");
    assert_eq!(
        agent.session().messages,
        [ConversationMessage::user_text("cancelled input")]
    );
}

struct CancelTool;
impl ToolExecutor for CancelTool {
    fn execute(&mut self, _: &str, _: &str) -> Result<String, ToolError> {
        panic!("context-aware execution required")
    }
    fn execute_with_context(
        &mut self,
        _: &str,
        _: &str,
        context: &RunContext,
    ) -> Result<String, ToolError> {
        context.cancel();
        Ok("first tool ran".into())
    }
}
#[test]
fn cancellation_completes_every_tool_result_in_the_durable_tree() {
    let project = Project::new();
    let script = Script {
        steps: vec![Ok(vec![
            AssistantEvent::ToolUse {
                id: "one".into(),
                name: "echo".into(),
                input: "1".into(),
            },
            AssistantEvent::ToolUse {
                id: "two".into(),
                name: "echo".into(),
                input: "2".into(),
            },
            AssistantEvent::MessageStop,
        ])]
        .into(),
        requests: Arc::new(Mutex::new(Vec::new())),
    };
    let mut agent = ConversationRuntime::new(
        Session::new(),
        script,
        CancelTool,
        PermissionPolicy::new(PermissionMode::DangerFullAccess),
        vec![],
    );
    let context = RunContext::new("s", "r", project.0.clone());
    assert!(agent
        .run_turn_with_context_events("tools", None, &context, &mut |_| {})
        .is_err());
    let original = agent.session().clone();
    assert_eq!(
        original
            .messages
            .iter()
            .filter(|message| message.role == MessageRole::Tool)
            .count(),
        2
    );
    agent
        .resume_session_tree(round_trip(agent.session_tree()))
        .expect("all tools paired on resume");
    assert_eq!(agent.session(), &original);
}

#[test]
fn repeated_compaction_preserves_context_archives_and_pre_compaction_branches() {
    let (mut agent, _) = runtime(vec![text("one"), text("two"), text("three"), text("four")]);
    agent.run_turn("first", None).expect("turn");
    agent.run_turn("second", None).expect("turn");
    let old_tip = agent
        .session_tree()
        .active_entry_id()
        .expect("tip")
        .to_owned();
    let original = agent.session().clone();
    let preview = agent.compact(compact_config());
    assert!(preview.removed_message_count > 0);
    assert_eq!(agent.session(), &original);
    agent.apply_compaction(compact_config());
    assert_eq!(agent.session(), &preview.compacted_session);
    assert_eq!(
        round_trip(agent.session_tree())
            .restore_session()
            .expect("restore first compaction"),
        *agent.session()
    );
    agent.run_turn("third", None).expect("turn");
    agent.run_turn("fourth", None).expect("turn");
    agent.apply_compaction(compact_config());
    let compacted = agent.session().clone();
    let tree = round_trip(agent.session_tree());
    assert_eq!(
        tree.restore_session().expect("restore repeated compaction"),
        compacted
    );
    assert_eq!(
        tree.active_branch()
            .iter()
            .filter(|entry| entry.kind == SessionEntryKind::Compaction)
            .count(),
        2
    );
    agent
        .resume_session_tree(tree)
        .expect("resume compacted branch");
    assert_eq!(agent.usage().cumulative_usage().input_tokens, 68);
    agent
        .fork_session_tree(&old_tip)
        .expect("select pre-compaction branch");
    assert_eq!(agent.session(), &original);
    assert_eq!(agent.usage().cumulative_usage().input_tokens, 34);
}

#[test]
fn automatic_compaction_is_recorded_in_the_tree() {
    let (agent, _) = runtime(vec![text("one"), text("two"), text("three")]);
    let mut agent = agent.with_auto_compaction_input_tokens_threshold(1);
    for input in ["first", "second", "third"] {
        agent.run_turn(input, None).expect("turn");
    }
    assert!(agent
        .session_tree()
        .active_branch()
        .iter()
        .any(|entry| entry.kind == SessionEntryKind::Compaction));
    assert_eq!(
        round_trip(agent.session_tree())
            .restore_session()
            .expect("restore auto compaction"),
        *agent.session()
    );
}

#[test]
fn model_markers_are_branch_metadata_and_system_events_are_explicit_context() {
    let (mut agent, requests) = runtime(vec![text("answer"), text("next")]);
    let system_id = agent.append_system_event("trusted host instruction");
    agent.record_model_change("host-model-v2");
    agent.run_turn("question", None).expect("turn");
    assert_eq!(agent.session_tree().active_model(), Some("host-model-v2"));
    assert_eq!(agent.session().messages.len(), 3);
    let branch_tip = agent
        .session_tree()
        .active_entry_id()
        .expect("tip")
        .to_owned();
    agent
        .fork_session_tree(&system_id)
        .expect("branch before model marker");
    assert_eq!(agent.session_tree().active_model(), None);
    agent.record_model_change("host-model-v3");
    agent.run_turn("different question", None).expect("turn");
    agent
        .fork_session_tree(&branch_tip)
        .expect("old model marker");
    assert_eq!(agent.session_tree().active_model(), Some("host-model-v2"));
    let captured = requests.lock().expect("requests");
    assert_eq!(captured[0].messages[0].role, MessageRole::System);
    assert_eq!(captured[0].system_prompt, ["host policy"]);
}

#[test]
fn linear_migration_preserves_all_blocks_usage_metadata_and_existing_archive() {
    let project = Project::new();
    let (mut agent, _) = runtime(vec![tool_events(), text("done")]);
    agent.run_turn("old tool turn", None).expect("turn");
    let mut legacy = agent.session().clone();
    legacy
        .archived
        .push(ConversationMessage::assistant_with_usage(
            vec![ContentBlock::Text {
                text: "archived".into(),
            }],
            Some(usage()),
        ));
    legacy.meta.parent_id = Some("parent-session".into());
    save_session(&project.0, "legacy", &mut legacy).expect("legacy save");
    let (_, migrated) = load_session_state(&project.0, "legacy").expect("read-only migration");
    assert!(!session_tree_path(&project.0, "legacy")
        .expect("path")
        .exists());
    assert_eq!(
        round_trip(&migrated).restore_session().expect("projection"),
        legacy
    );
    let persisted = load_or_migrate_session_tree(&project.0, "legacy").expect("persist migration");
    assert_eq!(persisted.restore_session().expect("projection"), legacy);
    let (mut resumed, _) = runtime(vec![]);
    resumed
        .resume_session_tree(persisted)
        .expect("resume legacy");
    assert_eq!(resumed.usage().cumulative_usage().input_tokens, 51);
}

fn display_tree(tree: &SessionTree) -> SessionTree {
    let mut value = serde_json::to_value(tree).expect("tree JSON");
    let object = value.as_object_mut().expect("object");
    for field in [
        "format_version",
        "baseline",
        "message_payloads",
        "compactions",
    ] {
        object.remove(field);
    }
    SessionTree::from_json(&value.to_string()).expect("old display tree")
}
#[test]
fn matching_legacy_display_tree_is_hydrated_instead_of_losing_tool_blocks() {
    let project = Project::new();
    let (mut agent, _) = runtime(vec![tool_events(), text("done")]);
    agent.run_turn("legacy", None).expect("turn");
    let mut legacy = agent.session().clone();
    save_session(&project.0, "old", &mut legacy).expect("save");
    let display = display_tree(agent.session_tree());
    assert!(display.restore_session().is_err());
    save_session_tree(&project.0, "old", &display).expect("old tree save");
    let (restored, tree) = load_session_state(&project.0, "old").expect("hydrate");
    assert_eq!(restored, legacy);
    assert_eq!(
        round_trip(&tree).restore_session().expect("projection"),
        legacy
    );
    legacy
        .messages
        .push(ConversationMessage::user_text("untracked edit"));
    save_session(&project.0, "old", &mut legacy).expect("external edit");
    assert!(load_session_state(&project.0, "old").is_err());
}

#[test]
fn tree_is_authoritative_if_export_is_stale_missing_or_corrupt() {
    let project = Project::new();
    let (mut agent, _) = runtime(vec![text("old"), text("new")]);
    agent.run_turn("root", None).expect("turn");
    agent.save_session_state(&project.0, "saved").expect("save");
    let export = load_session(&project.0, "saved").expect("legacy export");
    assert_eq!(&export, agent.session());
    assert_eq!(
        agent.session_tree().restore_session().expect("tree"),
        export
    );
    agent.fork_session_tree("entry-1").expect("fork");
    agent.run_turn("alternative", None).expect("turn");
    save_session_state(&project.0, "saved", &mut agent.session_tree().clone()).expect("new state");
    let expected = load_session_state(&project.0, "saved").expect("state").0;
    let mut stale = export;
    save_session(&project.0, "saved", &mut stale).expect("stale export");
    assert_eq!(
        load_session_state(&project.0, "saved")
            .expect("authoritative tree")
            .0,
        expected
    );
    let path = sessions_dir(&project.0).join("saved.json");
    std::fs::write(&path, "not JSON").expect("corrupt export");
    assert_eq!(
        load_session_state(&project.0, "saved")
            .expect("ignore corrupt export")
            .0,
        expected
    );
    std::fs::remove_file(path).expect("missing export");
    assert_eq!(
        load_session_state(&project.0, "saved")
            .expect("ignore missing export")
            .0,
        expected
    );
    assert_eq!(
        runtime::fork_session(&project.0, "saved", Some(1))
            .expect("fork tree-only session")
            .1
            .messages
            .len(),
        1
    );
}

#[test]
fn corrupted_tree_never_silently_falls_back_to_linear_export() {
    let project = Project::new();
    let mut session = Session::new();
    session
        .messages
        .push(ConversationMessage::user_text("valid export"));
    save_session(&project.0, "broken", &mut session).expect("export");
    std::fs::write(
        session_tree_path(&project.0, "broken").expect("path"),
        "not JSON",
    )
    .expect("broken tree");
    assert!(load_session_state(&project.0, "broken").is_err());
    assert!(load_or_migrate_session_tree(&project.0, "broken").is_err());
    assert_eq!(
        load_session(&project.0, "broken").expect("original export intact"),
        session
    );
}

#[test]
fn failed_export_save_still_leaves_a_recoverable_tree_commit() {
    let project = Project::new();
    let (mut agent, _) = runtime(vec![text("answer")]);
    agent.run_turn("question", None).expect("turn");
    std::fs::create_dir_all(sessions_dir(&project.0).join("partial.json"))
        .expect("block export with directory");
    let original = agent.session().clone();
    let original_tree = agent.session_tree().to_json().expect("original tree");
    assert!(agent.save_session_state(&project.0, "partial").is_err());
    assert_eq!(agent.session(), &original);
    assert_eq!(
        agent.session_tree().to_json().expect("unchanged tree"),
        original_tree
    );
    let (restored, _) =
        load_session_state(&project.0, "partial").expect("tree committed despite export failure");
    assert_eq!(restored.messages, agent.session().messages);
    assert_eq!(restored.archived, agent.session().archived);
    std::fs::remove_dir(sessions_dir(&project.0).join("partial.json"))
        .expect("remove export blocker");
    agent
        .save_session_state(&project.0, "partial")
        .expect("repair export");
    assert_eq!(
        load_session(&project.0, "partial").expect("repaired"),
        *agent.session()
    );
}

#[test]
fn invalid_tree_shapes_and_payloads_are_rejected_without_changing_runtime() {
    let (mut agent, _) = runtime(vec![text("answer")]);
    agent.run_turn("question", None).expect("turn");
    let original = agent.session_tree().to_json().expect("original");
    let base = serde_json::to_value(agent.session_tree()).expect("tree");
    let mut cases = Vec::new();
    for (pointer, replacement) in [
        ("/entries/entry-1/parent_id", json!("entry-2")),
        ("/entries/entry-1/parent_id", json!("missing")),
        ("/entries/entry-1/entry_id", json!("wrong-key")),
        ("/active_entry_id", json!("missing")),
        ("/format_version", json!(u32::MAX)),
        ("/message_payloads/entry-1", json!("{}")),
        (
            "/message_payloads/entry-1",
            json!(ConversationMessage::assistant(vec![]).to_json().render()),
        ),
        ("/baseline", json!("{}")),
    ] {
        let mut value = base.clone();
        *value.pointer_mut(pointer).expect("field") = replacement;
        cases.push(value);
    }
    for value in cases {
        assert!(SessionTree::from_json(&value.to_string()).is_err());
        let unchecked: SessionTree =
            serde_json::from_value(value).expect("structurally deserializable");
        // Direct serde Deserialize must not bypass validation or hang on cycles.
        assert!(agent.resume_session_tree(unchecked).is_err());
        assert_eq!(agent.session_tree().to_json().expect("unchanged"), original);
    }
}

#[test]
fn missing_typed_message_payload_never_falls_back_to_display_text() {
    let (mut agent, _) = runtime(vec![text("answer")]);
    agent.run_turn("question", None).expect("turn");
    let original = agent.session().clone();
    for id in ["entry-1", "entry-2"] {
        let mut value = serde_json::to_value(agent.session_tree()).expect("tree");
        value["message_payloads"]
            .as_object_mut()
            .expect("payloads")
            .remove(id);
        let tree = SessionTree::from_json(&value.to_string()).expect("readable history");
        assert!(tree.restore_session().is_err());
        assert!(agent.resume_session_tree(tree).is_err());
        assert_eq!(agent.session(), &original);
    }
}

#[test]
fn allocating_after_a_stale_or_wrapped_counter_never_overwrites_entries() {
    let mut tree = SessionTree::default();
    tree.append(SessionEntryKind::User, "one");
    let mut value = serde_json::to_value(&tree).expect("tree");
    for counter in [0, u64::MAX] {
        value["next_id"] = json!(counter);
        let mut restored =
            SessionTree::from_json(&value.to_string()).expect("stale counter allowed");
        let id = restored.append(SessionEntryKind::Assistant, "two");
        assert_ne!(id, "entry-1");
        assert_eq!(restored.get("entry-1").expect("original").content, "one");
        assert_eq!(restored.active_branch().len(), 2);
    }
}

#[test]
fn every_tree_and_state_path_rejects_path_like_ids() {
    let project = Project::new();
    for id in [
        "",
        "../escape",
        "a/b",
        "a\\b",
        ".hidden",
        "C:escape",
        "a\0b",
    ] {
        assert!(session_tree_path(&project.0, id).is_err());
        assert!(runtime::load_session_tree(&project.0, id).is_err());
        assert!(save_session_tree(&project.0, id, &SessionTree::default()).is_err());
        assert!(load_session_state(&project.0, id).is_err());
        assert!(save_session_state(&project.0, id, &mut SessionTree::default()).is_err());
    }
    assert!(!sessions_dir(&project.0).exists());
}

#[test]
fn invalid_tool_histories_cannot_replace_an_existing_runtime() {
    let (mut agent, _) = runtime(vec![text("answer")]);
    agent.run_turn("question", None).expect("turn");
    let original = agent.session_tree().to_json().expect("original");
    let call = ConversationMessage::assistant(vec![ContentBlock::ToolUse {
        id: "call".into(),
        name: "echo".into(),
        input: "{}".into(),
    }]);
    let result = ConversationMessage::tool_result("call", "echo", "done", false);
    let mut user_call = call.clone();
    user_call.role = MessageRole::User;
    for messages in [
        vec![call.clone()],
        vec![result.clone()],
        vec![
            call.clone(),
            ConversationMessage::user_text("interrupted exchange"),
        ],
        vec![
            call.clone(),
            ConversationMessage::tool_result("call", "wrong-name", "bad", false),
        ],
        vec![call.clone(), result.clone(), result.clone()],
        vec![user_call],
    ] {
        let mut session = Session::new();
        session.messages = messages;
        assert!(agent
            .resume_session_tree(SessionTree::from_linear_session(&session))
            .is_err());
        assert_eq!(agent.session_tree().to_json().expect("unchanged"), original);
    }
    // Tool ids are scoped to an exchange, not assumed globally unique forever.
    let mut valid = Session::new();
    valid.messages = vec![call.clone(), result.clone(), call, result];
    agent
        .resume_session_tree(SessionTree::from_linear_session(&valid))
        .expect("complete repeated exchanges");
}

#[test]
fn restored_runtime_keeps_explicit_extension_bindings_and_observers() {
    let project = Project::new();
    let directory = project.0.join(".toy/extensions");
    std::fs::create_dir_all(&directory).expect("extension directory");
    std::fs::write(directory.join("audit.json"), json!({
        "name": "audit", "tools": ["echo"], "events": ["agent_start"], "entrypoint": "never-execute"
    }).to_string()).expect("manifest");
    let mut bindings = runtime::ExtensionRuntime::new(
        runtime::ExtensionRegistry::discover_with_trust(&project.0, true)
            .expect("explicit discovery"),
        &["echo"],
    )
    .expect("registry");
    bindings
        .bind_tool("audit", "echo", |_, _| {
            runtime::ToolResult::success("extension result")
        })
        .expect("bind tool");
    let observed = Arc::new(AtomicU64::new(0));
    let counter = observed.clone();
    bindings
        .bind_event("audit", "agent_start", move |_, _| {
            counter.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
        .expect("bind observer");
    let (mut agent, _) = runtime(vec![
        vec![
            AssistantEvent::ToolUse {
                id: "extension-call".into(),
                name: "ext__audit__echo".into(),
                input: "payload".into(),
            },
            AssistantEvent::MessageStop,
        ],
        text("done"),
    ]);
    agent.set_extensions(bindings).expect("install");
    agent
        .resume_session_tree(round_trip(agent.session_tree()))
        .expect("resume");
    let summary = agent
        .run_turn("use extension", None)
        .expect("extension turn");
    assert_eq!(observed.load(Ordering::Relaxed), 1);
    assert!(
        matches!(&summary.tool_results[0].blocks[0], ContentBlock::ToolResult { output, .. } if output == "extension result")
    );
}

#[test]
fn invalid_compaction_deltas_are_rejected_atomically() {
    let (mut agent, _) = runtime(vec![text("one"), text("two")]);
    agent.run_turn("first", None).expect("turn");
    agent.run_turn("second", None).expect("turn");
    agent.apply_compaction(compact_config());
    let id = agent
        .session_tree()
        .active_entry_id()
        .expect("compaction")
        .to_owned();
    let original = agent.session_tree().to_json().expect("original");
    let base = serde_json::to_value(agent.session_tree()).expect("tree");
    for (field, replacement) in [
        ("removed_message_count", json!(0)),
        ("removed_message_count", json!(usize::MAX)),
        (
            "summary_message",
            json!(ConversationMessage::user_text("not system")
                .to_json()
                .render()),
        ),
        ("archive_record", json!("{}")),
    ] {
        let mut value = base.clone();
        value["compactions"][&id][field] = replacement;
        let unchecked: SessionTree = serde_json::from_value(value).expect("deserialize");
        assert!(agent.resume_session_tree(unchecked).is_err());
        assert_eq!(agent.session_tree().to_json().expect("unchanged"), original);
    }
}

#[test]
fn legacy_inactive_tool_branches_are_not_guessed_from_display_text() {
    let project = Project::new();
    let (mut agent, _) = runtime(vec![tool_events(), text("old"), text("new")]);
    agent.run_turn("root", None).expect("tool turn");
    let old_tip = agent
        .session_tree()
        .active_entry_id()
        .expect("old tip")
        .to_owned();
    agent.fork_session_tree("entry-1").expect("fork");
    agent.run_turn("alternative", None).expect("new branch");
    let mut legacy = agent.session().clone();
    save_session(&project.0, "legacy-branches", &mut legacy).expect("linear export");
    save_session_tree(
        &project.0,
        "legacy-branches",
        &display_tree(agent.session_tree()),
    )
    .expect("display tree");
    let (_, tree) =
        load_session_state(&project.0, "legacy-branches").expect("hydrate active branch");
    agent
        .resume_session_tree(tree)
        .expect("active branch is lossless");
    let before = agent.session().clone();
    assert!(agent.fork_session_tree(&old_tip).is_err());
    assert_eq!(agent.session(), &before);
    assert!(agent.session_tree().get(&old_tip).is_some());
}

#[test]
fn tree_save_failure_does_not_replace_the_existing_linear_export() {
    let project = Project::new();
    let mut old = Session::new();
    old.messages
        .push(ConversationMessage::user_text("old export"));
    save_session(&project.0, "blocked", &mut old).expect("old export");
    std::fs::create_dir(session_tree_path(&project.0, "blocked").expect("path"))
        .expect("block tree destination");
    let (mut agent, _) = runtime(vec![text("new answer")]);
    agent.run_turn("new question", None).expect("turn");
    let before = agent.session_tree().to_json().expect("before");
    assert!(agent.save_session_state(&project.0, "blocked").is_err());
    assert_eq!(agent.session_tree().to_json().expect("unchanged"), before);
    assert_eq!(
        load_session(&project.0, "blocked").expect("old export intact"),
        old
    );
    assert!(std::fs::read_dir(sessions_dir(&project.0))
        .expect("session directory")
        .all(|entry| {
            !entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
        }));
}

#[test]
fn edited_context_records_only_the_changed_span_and_preserves_original_tip() {
    let (mut agent, _) = runtime(vec![text("one"), text("two")]);
    agent.run_turn("first", None).expect("turn");
    agent.run_turn("second", None).expect("turn");
    let original = agent.session().clone();
    let old_tip = agent
        .session_tree()
        .active_entry_id()
        .expect("tip")
        .to_owned();
    let mut edited = original.messages.clone();
    edited[1].blocks = vec![ContentBlock::Text {
        text: "edited answer".into(),
    }];
    let revision = agent
        .replace_active_messages(edited.clone())
        .expect("edit")
        .expect("revision");
    assert_eq!(agent.session().messages, edited);
    assert_eq!(agent.session().meta, original.meta);
    assert_eq!(agent.session().archived, original.archived);
    let tree = serde_json::to_value(agent.session_tree()).expect("tree");
    let delta = &tree["context_revisions"][&revision];
    assert_eq!(tree["format_version"], 2);
    assert_eq!(delta["start"], 1);
    assert_eq!(delta["removed_message_count"], 1);
    assert_eq!(
        delta["inserted_messages"]
            .as_array()
            .expect("payloads")
            .len(),
        1
    );
    assert_eq!(agent.usage().cumulative_usage().input_tokens, 34);
    agent
        .resume_session_tree(round_trip(agent.session_tree()))
        .expect("resume edit");
    let new_tip = agent
        .session_tree()
        .active_entry_id()
        .expect("new tip")
        .to_owned();
    agent.fork_session_tree(&old_tip).expect("original");
    assert_eq!(agent.session(), &original);
    agent.fork_session_tree(&new_tip).expect("edited");
    assert_eq!(agent.session().messages, edited);
}

#[test]
fn context_deletion_keeps_complete_tool_history_available_at_the_old_tip() {
    let (mut agent, _) = runtime(vec![tool_events(), text("done")]);
    agent.run_turn("use tool", None).expect("turn");
    let original = agent.session().clone();
    let old_tip = agent
        .session_tree()
        .active_entry_id()
        .expect("tip")
        .to_owned();
    let mut messages = original.messages.clone();
    messages.drain(1..3);
    agent
        .replace_active_messages(messages.clone())
        .expect("delete complete exchange");
    assert_eq!(agent.session().messages, messages);
    assert_eq!(
        round_trip(agent.session_tree())
            .restore_session()
            .expect("restore"),
        *agent.session()
    );
    agent.fork_session_tree(&old_tip).expect("original");
    assert_eq!(agent.session(), &original);
}

#[test]
fn incomplete_tool_edits_are_rejected_without_mutating_tree_context_or_usage() {
    let (mut agent, _) = runtime(vec![tool_events(), text("done")]);
    agent.run_turn("use tool", None).expect("turn");
    let original = agent.session().clone();
    let tree = agent.session_tree().to_json().expect("tree");
    let usage = agent.usage().cumulative_usage();
    for index in [1, 2] {
        let mut messages = original.messages.clone();
        messages.remove(index);
        assert!(agent.replace_active_messages(messages).is_err());
        assert_eq!(agent.session(), &original);
        assert_eq!(
            agent.session_tree().to_json().expect("unchanged tree"),
            tree
        );
        assert_eq!(agent.usage().cumulative_usage(), usage);
    }
}

#[test]
fn context_truncation_clear_and_noop_preserve_auditable_history() {
    let (mut agent, _) = runtime(vec![text("one"), text("two")]);
    agent.run_turn("first", None).expect("turn");
    agent.run_turn("second", None).expect("turn");
    let original = agent.session().clone();
    let old_tip = agent
        .session_tree()
        .active_entry_id()
        .expect("tip")
        .to_owned();
    let before = agent.session_tree().to_json().expect("tree");
    assert!(agent
        .replace_active_messages(original.messages.clone())
        .expect("noop")
        .is_none());
    assert_eq!(agent.session_tree().to_json().expect("unchanged"), before);
    agent
        .replace_active_messages(original.messages[..2].to_vec())
        .expect("truncate");
    assert_eq!(agent.usage().cumulative_usage().input_tokens, 17);
    let truncated_tip = agent
        .session_tree()
        .active_entry_id()
        .expect("truncated tip")
        .to_owned();
    agent.replace_active_messages(Vec::new()).expect("clear");
    assert_eq!(agent.session().messages, Vec::<ConversationMessage>::new());
    assert_eq!(agent.usage().cumulative_usage(), TokenUsage::default());
    let cleared_tip = agent
        .session_tree()
        .active_entry_id()
        .expect("cleared tip")
        .to_owned();
    agent.fork_session_tree(&old_tip).expect("original");
    assert_eq!(agent.session(), &original);
    agent.fork_session_tree(&truncated_tip).expect("truncated");
    assert_eq!(agent.session().messages, original.messages[..2]);
    agent.fork_session_tree(&cleared_tip).expect("cleared");
    assert_eq!(agent.session().messages, Vec::<ConversationMessage>::new());
}

#[test]
fn revisions_of_compacted_context_preserve_archives_and_survive_state_save() {
    let project = Project::new();
    let (mut agent, _) = runtime(vec![text("one"), text("two"), text("three")]);
    agent.run_turn("first", None).expect("turn");
    agent.run_turn("second", None).expect("turn");
    agent.apply_compaction(compact_config());
    agent.run_turn("third", None).expect("turn");
    agent.apply_compaction(compact_config());
    let original = agent.session().clone();
    let old_tip = agent
        .session_tree()
        .active_entry_id()
        .expect("tip")
        .to_owned();
    let mut messages = original.messages.clone();
    assert_eq!(messages[0].role, MessageRole::System);
    messages[0].blocks = vec![ContentBlock::Text {
        text: "corrected memory".into(),
    }];
    agent
        .replace_active_messages(messages.clone())
        .expect("edit memory");
    assert_eq!(agent.session().archived, original.archived);
    assert_eq!(agent.usage().cumulative_usage().input_tokens, 51);
    agent
        .save_session_state(&project.0, "revised")
        .expect("save");
    let (loaded, tree) = load_session_state(&project.0, "revised").expect("load");
    assert_eq!(loaded, *agent.session());
    agent.resume_session_tree(tree).expect("resume");
    assert_eq!(agent.session().messages, messages);
    agent
        .fork_session_tree(&old_tip)
        .expect("old compacted tip");
    assert_eq!(agent.session().messages, original.messages);
    assert_eq!(agent.session().archived, original.archived);
    agent
        .replace_active_messages(Vec::new())
        .expect("clear active context");
    assert_eq!(agent.session().messages, Vec::<ConversationMessage>::new());
    assert_eq!(agent.session().archived, original.archived);
    assert_eq!(
        round_trip(agent.session_tree())
            .restore_session()
            .expect("cleared restore"),
        *agent.session()
    );
}

#[test]
fn subsequent_turns_and_compaction_never_downgrade_revision_format() {
    let (mut agent, requests) = runtime(vec![text("old"), text("new")]);
    agent.run_turn("first", None).expect("turn");
    let mut messages = agent.session().messages.clone();
    messages[1] = ConversationMessage::assistant(vec![ContentBlock::Text {
        text: "corrected".into(),
    }]);
    agent.replace_active_messages(messages).expect("edit");
    agent.run_turn("second", None).expect("next turn");
    let request = requests.lock().expect("requests");
    assert_eq!(
        request[1].messages[1].blocks,
        agent.session().messages[1].blocks
    );
    drop(request);
    assert_eq!(
        serde_json::to_value(agent.session_tree()).expect("tree")["format_version"],
        2
    );
    agent.apply_compaction(compact_config());
    let tree = round_trip(agent.session_tree());
    assert_eq!(
        serde_json::to_value(&tree).expect("tree")["format_version"],
        2
    );
    assert_eq!(tree.restore_session().expect("restore"), *agent.session());
}

#[test]
fn malformed_revision_deltas_cannot_replace_runtime_state() {
    let (mut agent, _) = runtime(vec![text("answer")]);
    agent.run_turn("question", None).expect("turn");
    agent
        .replace_active_messages(vec![ConversationMessage::user_text("changed")])
        .expect("edit");
    let original = agent.session_tree().to_json().expect("tree");
    let tip = agent
        .session_tree()
        .active_entry_id()
        .expect("tip")
        .to_owned();
    let base = serde_json::to_value(agent.session_tree()).expect("tree");
    let delta_path = format!("/context_revisions/{tip}");
    for (path, value) in [
        ("/format_version".to_owned(), json!(1)),
        ("/context_revisions".to_owned(), json!({})),
        (format!("/entries/{tip}/kind"), json!("model_change")),
        (format!("{delta_path}/start"), json!(usize::MAX)),
        (
            format!("{delta_path}/removed_message_count"),
            json!(usize::MAX),
        ),
        (format!("{delta_path}/inserted_messages"), json!(["{}"])),
        (
            delta_path.clone(),
            json!({"start": 0, "removed_message_count": 0, "inserted_messages": []}),
        ),
        (
            delta_path.clone(),
            json!({"start": 3, "removed_message_count": 0,
                "inserted_messages": [ConversationMessage::user_text("out of bounds").to_json().render()]}),
        ),
        (
            delta_path,
            json!({"start": 0, "removed_message_count": 2,
            "inserted_messages": [ConversationMessage::tool_result("missing", "echo", "bad", false).to_json().render()]}),
        ),
    ] {
        let mut mutated = base.clone();
        *mutated.pointer_mut(&path).expect("field") = value;
        let unchecked: SessionTree =
            serde_json::from_value(mutated).expect("unchecked deserialize");
        assert!(
            agent.resume_session_tree(unchecked).is_err(),
            "accepted {path}"
        );
        assert_eq!(agent.session_tree().to_json().expect("unchanged"), original);
    }
}

#[test]
fn insertion_into_empty_context_and_prepend_append_edits_round_trip() {
    let (mut agent, _) = runtime(vec![]);
    for messages in [
        vec![ConversationMessage::user_text("middle")],
        vec![
            ConversationMessage::user_text("prefix"),
            ConversationMessage::user_text("middle"),
        ],
        vec![
            ConversationMessage::user_text("prefix"),
            ConversationMessage::user_text("middle"),
            ConversationMessage::user_text("suffix"),
        ],
    ] {
        agent
            .replace_active_messages(messages.clone())
            .expect("insert");
        agent
            .resume_session_tree(round_trip(agent.session_tree()))
            .expect("resume");
        assert_eq!(agent.session().messages, messages);
    }
}

#[test]
fn tree_projection_preserves_older_in_memory_session_versions() {
    let mut old = Session::new();
    old.version = 1;
    old.messages
        .push(ConversationMessage::user_text("legacy version"));
    let tree = SessionTree::from_linear_session(&old);
    assert_eq!(
        round_trip(&tree).restore_session().expect("projection"),
        old
    );
}
