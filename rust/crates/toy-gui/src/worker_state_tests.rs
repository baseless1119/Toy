use super::*;
use crate::test_support::{branched, Project};
use runtime::{
    ApiClient, ApiRequest, AssistantEvent, ContentBlock, RuntimeError, StaticToolExecutor,
};
use std::collections::VecDeque;
use std::time::Duration;

struct Script(VecDeque<Vec<AssistantEvent>>);
impl ApiClient for Script {
    fn stream(&mut self, _: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
        Ok(self.0.pop_front().expect("scripted provider call"))
    }
}

#[test]
fn cancellation_final_state_uses_real_ids_full_outputs_and_preserves_other_branches() {
    let project = Project::new();
    let (tree, old_tip) = branched();
    let before = tree.restore_session().expect("before");
    let context = runtime::RunContext::new("seed", "test", project.0.clone());
    let token = context.clone();
    let tools = StaticToolExecutor::new()
        .register("cancel", |_| Ok("full tool output\n".repeat(10_000)))
        .register("never", |_| {
            panic!("cancelled tool must have no side effects")
        });
    let script = Script(VecDeque::from([vec![
        AssistantEvent::TextDelta("first".into()),
        AssistantEvent::ToolUse {
            id: "actual-first".into(),
            name: "cancel".into(),
            input: "{\"line\":\"a\\nb\"}".into(),
        },
        AssistantEvent::ToolUse {
            id: "actual-skipped".into(),
            name: "never".into(),
            input: "{}".into(),
        },
        AssistantEvent::MessageStop,
    ]]));
    let mut conversation = ConversationRuntime::new(
        before.clone(),
        script,
        tools,
        permission_policy(PermissionMode::DangerFullAccess),
        vec![],
    );
    conversation.resume_session_tree(tree).expect("resume");
    let result =
        conversation.run_turn_with_context_events("new question", None, &context, &mut |event| {
            if matches!(event, runtime::AgentEvent::ToolCallEnd { id, .. } if id == "actual-first")
            {
                token.cancel();
            }
        });
    assert!(result.is_err());
    let expected = conversation.session().clone();
    let UiEvent::SessionFinished {
        tree: Some(mut final_tree),
        error,
        save_error,
    } = finish_conversation(
        &mut conversation,
        &project.0,
        "seed",
        result.err().map(|error| error.to_string()),
    )
    else {
        panic!("missing canonical state")
    };
    assert!(error.is_some());
    assert!(save_error.is_none());
    assert_eq!(
        final_tree
            .restore_session()
            .expect("final context")
            .messages,
        expected.messages
    );
    let disk = runtime::load_session_state(&project.0, "seed")
        .expect("disk")
        .0;
    assert_eq!(disk.messages, expected.messages);
    let results: Vec<_> = disk
        .messages
        .iter()
        .flat_map(|message| &message.blocks)
        .filter_map(|block| match block {
            ContentBlock::ToolResult {
                tool_use_id,
                output,
                is_error,
                ..
            } => Some((tool_use_id.as_str(), output.as_str(), *is_error)),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 2);
    assert_eq!(
        results[0],
        (
            "actual-first",
            "full tool output\n".repeat(10_000).as_str(),
            false
        )
    );
    assert_eq!(results[1].0, "actual-skipped");
    assert!(results[1].2);
    final_tree.fork(&old_tip).expect("original branch");
    assert_eq!(
        final_tree.restore_session().expect("old context").messages,
        before.messages[..2]
    );
}

#[test]
fn final_state_survives_export_failure_after_authoritative_tree_commit() {
    let project = Project::new();
    let (tree, _) = branched();
    let mut conversation = ConversationRuntime::new(
        tree.restore_session().expect("session"),
        Script(VecDeque::new()),
        StaticToolExecutor::new(),
        permission_policy(PermissionMode::ReadOnly),
        vec![],
    );
    conversation.resume_session_tree(tree).expect("restore");
    conversation.append_system_event("canonical state after error");
    let export = runtime::sessions_dir(&project.0).join("seed.json");
    std::fs::create_dir_all(&export).expect("blocked export");
    let UiEvent::SessionFinished {
        tree: Some(final_tree),
        error,
        save_error,
    } = finish_conversation(
        &mut conversation,
        &project.0,
        "seed",
        Some("provider failed".into()),
    )
    else {
        panic!("missing canonical state")
    };
    assert_eq!(error.as_deref(), Some("provider failed"));
    assert!(save_error.is_some());
    assert_eq!(final_tree, *conversation.session_tree());
    assert_eq!(
        runtime::load_session_state(&project.0, "seed")
            .expect("tree committed despite failed export")
            .0
            .messages,
        conversation.session().messages
    );
}

#[test]
fn setup_failure_also_reports_canonical_save_completion() {
    let project = Project::new();
    let (tx, rx) = mpsc::channel();
    let tree = branched().0;
    spawn_turn(
        TurnRequest {
            project_root: project.0.clone(),
            session_id: "seed".into(),
            tree: tree.clone(),
            settings: Settings {
                inject_file: "\0".into(),
                ..Settings::default()
            },
            permission_mode: PermissionMode::ReadOnly,
            user_input: "not accepted by runtime".into(),
        },
        tx,
        TurnControl::new(Arc::new(AtomicBool::new(false))),
    );
    let event = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("setup final state");
    let UiEvent::SessionFinished {
        tree: Some(saved),
        error: Some(_),
        save_error: None,
    } = event
    else {
        panic!("expected saved setup error, got {event:?}")
    };
    assert_eq!(
        saved.restore_session().expect("context").messages,
        tree.restore_session().expect("original").messages
    );
    assert_eq!(
        runtime::load_session_state(&project.0, "seed")
            .expect("setup state saved")
            .1,
        saved
    );
}

#[test]
fn permission_wait_is_cancelled_even_while_ui_keeps_reply_channel_open() {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut prompter = GuiPermissionPrompter {
        tx: super::EventSink::new(tx, None),
        granted_tools: HashSet::new(),
        control: TurnControl::new(cancel.clone()),
    };
    let (result_tx, result_rx) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        let policy = permission_policy(PermissionMode::WorkspaceWrite);
        result_tx
            .send(policy.authorize("bash", "{\"command\":\"echo test\"}", Some(&mut prompter)))
            .expect("decision");
    });
    let UiEvent::PermissionRequest { reply, .. } = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("approval prompt")
    else {
        panic!("request expected")
    };
    cancel.store(true, Ordering::Release);
    assert!(matches!(
        result_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("cancel without reply"),
        runtime::PermissionOutcome::Deny { .. }
    ));
    drop(reply);
    thread.join().expect("permission waiter exited");
}
