use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use runtime::{
    ApiRequest, AssistantEvent, ContentBlock, ConversationMessage, RuntimeError, ToolError,
};

use super::*;
use crate::test_support::{rich_tree, Project};

struct Script {
    responses: VecDeque<Result<Vec<AssistantEvent>, RuntimeError>>,
    requests: Arc<Mutex<Vec<ApiRequest>>>,
}
impl ApiClient for Script {
    fn stream(&mut self, request: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
        self.requests.lock().unwrap().push(request);
        self.responses.pop_front().expect("script exhausted")
    }
}
struct Echo;
impl ToolExecutor for Echo {
    fn execute(&mut self, name: &str, input: &str) -> Result<String, ToolError> {
        assert_eq!(name, "echo");
        Ok(input.into())
    }
}
fn run(
    tree: SessionTree,
    responses: Vec<Result<Vec<AssistantEvent>, RuntimeError>>,
    context: &RunContext,
) -> (TurnOutcome, Vec<ApiRequest>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let conversation = ConversationRuntime::new(
        Session::new(),
        Script {
            responses: responses.into(),
            requests: requests.clone(),
        },
        Echo,
        PermissionPolicy::new(PermissionMode::DangerFullAccess),
        vec!["host prompt".into()],
    );
    let outcome = run_canonical_turn(conversation, tree, "new root".into(), context);
    let captured = requests.lock().unwrap().clone();
    (outcome, captured)
}
fn answer() -> Vec<AssistantEvent> {
    vec![
        AssistantEvent::TextDelta("new answer".into()),
        AssistantEvent::MessageStop,
    ]
}

#[test]
fn canonical_restore_preserves_archive_revisions_branches_and_real_tool_ids() {
    let project = Project::new();
    let (tree, old_tip, old_messages) = rich_tree();
    let before = tree.restore_session().expect("before");
    let (mut outcome, requests) = run(
        tree,
        vec![
            Ok(vec![
                AssistantEvent::ToolUse {
                    id: "actual-call-id".into(),
                    name: "echo".into(),
                    input: "{\"x\":1}".into(),
                },
                AssistantEvent::MessageStop,
            ]),
            Ok(answer()),
        ],
        &RunContext::new("session", "turn", project.0.clone()),
    );
    assert!(outcome.error.is_none());
    let mut initial = before.messages.clone();
    initial.push(ConversationMessage::user_text("new root"));
    assert_eq!(requests[0].messages, initial);
    assert_eq!(requests[0].system_prompt, vec!["host prompt"]);
    let restored = outcome.tree.restore_session().expect("restored");
    assert_eq!(restored.archived, before.archived);
    assert_eq!(restored.meta.title, before.meta.title);
    assert!(restored
        .messages
        .iter()
        .flat_map(|message| &message.blocks)
        .any(|block| matches!(
            block, ContentBlock::ToolResult { tool_use_id, output, .. }
            if tool_use_id == "actual-call-id" && output == "{\"x\":1}"
        )));
    outcome.tree.fork(&old_tip).expect("old tip");
    assert_eq!(
        outcome
            .tree
            .restore_session()
            .expect("old context")
            .messages,
        old_messages
    );
}

#[test]
fn provider_error_still_returns_a_checkpoint_without_fake_assistant_content() {
    let project = Project::new();
    let mut owner = project.owner();
    let (id, _) = owner.for_chat("chat").expect("route");
    let (tree, old_tip, original) = rich_tree();
    let before = tree.restore_session().expect("before");
    let (outcome, requests) = run(
        tree,
        vec![Err(RuntimeError::new("provider fixture failure"))],
        &RunContext::new(&id, "turn", project.0.clone()),
    );
    assert_eq!(requests.len(), 1);
    assert!(outcome.error.unwrap().contains("provider fixture failure"));
    let saved = owner
        .checkpoint(&id, outcome.tree)
        .expect("save on failure");
    let mut expected = before.messages;
    expected.push(ConversationMessage::user_text("new root"));
    assert_eq!(saved.messages, expected);
    assert_eq!(saved.archived, before.archived);
    let (_, mut restarted) = project.owner().for_chat("chat").expect("restart");
    restarted.fork(&old_tip).expect("old branch");
    assert_eq!(restarted.restore_session().expect("old").messages, original);
}

#[test]
fn pre_cancelled_runtime_records_only_canonical_input_and_can_be_saved() {
    let project = Project::new();
    let mut owner = project.owner();
    let (id, tree) = owner.for_chat("chat").expect("route");
    let context = RunContext::new(&id, "cancelled", project.0.clone());
    context.cancel();
    let (outcome, requests) = run(tree, vec![], &context);
    assert_eq!(requests, Vec::<ApiRequest>::new());
    assert!(outcome.error.unwrap().contains("cancelled"));
    let saved = owner
        .checkpoint(&id, outcome.tree)
        .expect("cancel checkpoint");
    assert_eq!(
        saved.messages,
        vec![ConversationMessage::user_text("new root")]
    );
    assert_eq!(
        project
            .owner()
            .for_chat("chat")
            .expect("restart")
            .1
            .restore_session()
            .expect("projection"),
        saved
    );
}

#[test]
fn failed_tree_resume_never_calls_provider_or_appends_input() {
    let project = Project::new();
    let mut tree = SessionTree::from_linear_session(&Session::new());
    tree.append_message(&ConversationMessage::assistant(vec![
        ContentBlock::ToolUse {
            id: "incomplete".into(),
            name: "echo".into(),
            input: "{}".into(),
        },
    ]));
    let before = tree.clone();
    let (outcome, requests) = run(
        tree,
        vec![],
        &RunContext::new("session", "turn", project.0.clone()),
    );
    assert!(outcome.error.unwrap().contains("恢复会话树失败"));
    assert_eq!(requests, Vec::<ApiRequest>::new());
    assert_eq!(outcome.tree, before);
}
