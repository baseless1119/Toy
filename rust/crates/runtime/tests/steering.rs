use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use runtime::{
    AgentEvent, ApiClient, ApiRequest, AssistantEvent, ContentBlock, ConversationMessage,
    ConversationRuntime, MessageRole, PermissionMode, PermissionPolicy, RunContext, RunQueue,
    RuntimeError, Session, SessionTree, ToolError, ToolExecutor,
};

type Reply = Result<Vec<AssistantEvent>, RuntimeError>;
type Requests = Rc<RefCell<Vec<Vec<ConversationMessage>>>>;
struct ScriptedApi {
    replies: VecDeque<Reply>,
    requests: Requests,
}
impl ApiClient for ScriptedApi {
    fn stream(&mut self, request: ApiRequest) -> Reply {
        self.requests.borrow_mut().push(request.messages);
        self.replies.pop_front().expect("no unexpected model call")
    }
}
struct Tools {
    calls: Rc<RefCell<Vec<String>>>,
    cancel: Option<RunContext>,
}
impl ToolExecutor for Tools {
    fn execute(&mut self, _: &str, input: &str) -> Result<String, ToolError> {
        self.calls.borrow_mut().push(input.into());
        if let Some(context) = self.cancel.take() {
            context.cancel();
        }
        Ok(format!("result-{input}"))
    }
}
struct Fixture {
    runtime: ConversationRuntime<ScriptedApi, Tools>,
    requests: Requests,
    calls: Rc<RefCell<Vec<String>>>,
}
fn fixture(replies: Vec<Reply>, cancel: Option<RunContext>) -> Fixture {
    let requests = Rc::new(RefCell::new(Vec::new()));
    let calls = Rc::new(RefCell::new(Vec::new()));
    Fixture {
        runtime: ConversationRuntime::new(
            Session::new(),
            ScriptedApi {
                replies: replies.into(),
                requests: requests.clone(),
            },
            Tools {
                calls: calls.clone(),
                cancel,
            },
            PermissionPolicy::new(PermissionMode::ReadOnly)
                .with_tool_requirement("read_file", PermissionMode::ReadOnly),
            vec![],
        ),
        requests,
        calls,
    }
}
fn text(value: &str) -> Vec<AssistantEvent> {
    vec![
        AssistantEvent::TextDelta(value.into()),
        AssistantEvent::MessageStop,
    ]
}
fn tool_batch() -> Vec<AssistantEvent> {
    ["a", "b"]
        .into_iter()
        .map(|id| AssistantEvent::ToolUse {
            id: id.into(),
            name: "read_file".into(),
            input: id.into(),
        })
        .chain([AssistantEvent::MessageStop])
        .collect()
}
fn users(messages: &[ConversationMessage]) -> Vec<&str> {
    messages
        .iter()
        .filter(|message| message.role == MessageRole::User)
        .map(|message| {
            let ContentBlock::Text { text } = &message.blocks[0] else {
                panic!("user text")
            };
            text.as_str()
        })
        .collect()
}
fn canonical(fixture: &mut Fixture) {
    let original = fixture.runtime.session().clone();
    let tree = SessionTree::from_json(&fixture.runtime.session_tree().to_json().expect("encode"))
        .expect("decode");
    fixture
        .runtime
        .resume_session_tree(tree)
        .expect("complete context can resume");
    assert_eq!(*fixture.runtime.session(), original);
}
fn lifecycle(events: &[AgentEvent]) -> Vec<&'static str> {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::AgentStart => Some("agent_start"),
            AgentEvent::TurnStart => Some("turn_start"),
            AgentEvent::TurnEnd => Some("turn_end"),
            AgentEvent::AgentEnd => Some("agent_end"),
            AgentEvent::AgentSettled => Some("settled"),
            _ => None,
        })
        .collect()
}

#[test]
fn steering_waits_for_the_entire_tool_batch_and_never_takes_follow_up() {
    let mut fixture = fixture(vec![Ok(tool_batch()), Ok(text("finished"))], None);
    let mut queue = RunQueue::default();
    queue.enqueue_follow_up("later");
    queue.enqueue_steering("prioritize this");
    let mut events = Vec::new();
    let polls = Cell::new(0);
    let summary = fixture
        .runtime
        .run_turn_in_batch_with_steering(
            "root",
            None,
            &RunContext::detached(),
            &mut |e| events.push(e),
            &mut || {
                assert_eq!(
                    *fixture.calls.borrow(),
                    ["a", "b"],
                    "all tools finish before any steering poll"
                );
                polls.set(polls.get() + 1);
                queue.drain_steering()
            },
        )
        .expect("steered turn");
    assert_eq!(polls.get(), 2);
    assert_eq!(summary.iterations, 2);
    assert_eq!(summary.tool_results.len(), 2);
    let requests = fixture.requests.borrow();
    assert_eq!(requests.len(), 2);
    assert_eq!(users(&requests[0]), ["root"]);
    assert_eq!(users(&requests[1]), ["root", "prioritize this"]);
    assert_eq!(requests[1][2].role, MessageRole::Tool);
    assert_eq!(requests[1][3].role, MessageRole::Tool);
    assert_eq!(requests[1][4].role, MessageRole::User);
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.drain_next().expect("follow-up").into_input(), "later");
    assert_eq!(
        lifecycle(&events),
        ["agent_start", "turn_start", "turn_end", "agent_end"]
    );
    drop(requests);
    canonical(&mut fixture);
}

#[test]
fn text_only_assistants_accept_one_fifo_input_per_iteration_without_new_lifecycles() {
    let mut fixture = fixture(
        vec![Ok(text("initial")), Ok(text("one")), Ok(text("two"))],
        None,
    );
    let mut queue = RunQueue::default();
    queue.enqueue_follow_up("later");
    queue.enqueue_steering("first");
    queue.enqueue_steering("second");
    let mut events = Vec::new();
    let summary = fixture
        .runtime
        .run_turn_in_batch_with_steering(
            "root",
            None,
            &RunContext::detached(),
            &mut |e| events.push(e),
            &mut || queue.drain_steering(),
        )
        .expect("steered turn");
    assert_eq!(summary.iterations, 3);
    assert_eq!(summary.assistant_messages.len(), 3);
    let requests = fixture.requests.borrow();
    assert_eq!(users(&requests[0]), ["root"]);
    assert_eq!(users(&requests[1]), ["root", "first"]);
    assert_eq!(users(&requests[2]), ["root", "first", "second"]);
    assert_eq!(queue.len(), 1);
    assert_eq!(
        lifecycle(&events),
        ["agent_start", "turn_start", "turn_end", "agent_end"]
    );
    drop(requests);
    canonical(&mut fixture);
}

#[test]
fn cancellation_completes_skipped_tool_results_without_polling_or_executing_them() {
    let context = RunContext::detached();
    let mut fixture = fixture(vec![Ok(tool_batch())], Some(context.clone()));
    let mut queue = RunQueue::default();
    queue.enqueue_steering("still pending");
    let mut events = Vec::new();
    let result = fixture.runtime.run_turn_in_batch_with_steering(
        "root",
        None,
        &context,
        &mut |e| events.push(e),
        &mut || panic!("cancelled boundary must not dequeue"),
    );
    assert!(result.is_err());
    assert_eq!(*fixture.calls.borrow(), ["a"]);
    assert_eq!(fixture.requests.borrow().len(), 1);
    assert_eq!(fixture.runtime.session().messages.len(), 4);
    assert!(
        matches!(&fixture.runtime.session().messages[3].blocks[0], ContentBlock::ToolResult { tool_use_id, is_error: true, .. } if tool_use_id == "b")
    );
    assert_eq!(queue.len(), 1);
    assert_eq!(
        lifecycle(&events),
        ["agent_start", "turn_start", "agent_end"]
    );
    canonical(&mut fixture);
}

#[test]
fn cancellation_during_transfer_records_the_consumed_input_before_stopping() {
    let context = RunContext::detached();
    let mut fixture = fixture(vec![Ok(text("initial"))], None);
    let mut queue = RunQueue::default();
    queue.enqueue_steering("transferred");
    queue.enqueue_steering("not transferred");
    let result = fixture.runtime.run_turn_in_batch_with_steering(
        "root",
        None,
        &context,
        &mut |_| {},
        &mut || {
            context.cancel();
            queue.drain_steering()
        },
    );
    assert!(result.is_err());
    assert_eq!(fixture.requests.borrow().len(), 1);
    assert_eq!(
        users(&fixture.runtime.session().messages),
        ["root", "transferred"]
    );
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.drain_steering().as_deref(), Some("not transferred"));
    canonical(&mut fixture);
}

#[test]
fn provider_failure_keeps_transferred_input_and_leaves_other_work_pending() {
    let mut fixture = fixture(
        vec![
            Ok(text("initial")),
            Err(RuntimeError::new("injected provider failure")),
        ],
        None,
    );
    let mut queue = RunQueue::default();
    queue.enqueue_steering("transferred");
    queue.enqueue_steering("pending steering");
    queue.enqueue_follow_up("pending follow-up");
    let mut events = Vec::new();
    let error = fixture
        .runtime
        .run_turn_in_batch_with_steering(
            "root",
            None,
            &RunContext::detached(),
            &mut |e| events.push(e),
            &mut || queue.drain_steering(),
        )
        .expect_err("provider fails");
    assert_eq!(error.to_string(), "injected provider failure");
    assert_eq!(fixture.requests.borrow().len(), 2);
    assert_eq!(
        users(&fixture.runtime.session().messages),
        ["root", "transferred"]
    );
    assert_eq!(queue.len(), 2);
    assert_eq!(
        lifecycle(&events),
        ["agent_start", "turn_start", "agent_end"]
    );
    canonical(&mut fixture);
}

#[test]
fn exhausted_model_budget_never_takes_unserviceable_steering() {
    for reply in [text("finished"), tool_batch()] {
        let has_tools = matches!(&reply[0], AssistantEvent::ToolUse { .. });
        let mut fixture = fixture(vec![Ok(reply)], None);
        fixture.runtime = fixture.runtime.with_max_iterations(1);
        let mut queue = RunQueue::default();
        queue.enqueue_steering("pending");
        let result = fixture.runtime.run_turn_in_batch_with_steering(
            "root",
            None,
            &RunContext::detached(),
            &mut |_| {},
            &mut || panic!("no budget for a second model call"),
        );
        assert_eq!(
            result.is_err(),
            has_tools,
            "legacy tool-loop limit still errors, completed text still succeeds"
        );
        assert_eq!(fixture.requests.borrow().len(), 1);
        assert_eq!(users(&fixture.runtime.session().messages), ["root"]);
        assert_eq!(queue.len(), 1);
        canonical(&mut fixture);
    }
}

#[test]
fn already_cancelled_call_leaves_work_for_a_fresh_context() {
    let context = RunContext::detached();
    context.cancel();
    let mut fixture = fixture(vec![Ok(text("fresh response"))], None);
    let mut queue = RunQueue::default();
    queue.enqueue_steering("pending");
    assert!(fixture
        .runtime
        .run_turn_in_batch_with_steering(
            "cancelled root",
            None,
            &context,
            &mut |_| {},
            &mut || panic!("cancelled run cannot consume work")
        )
        .is_err());
    assert!(fixture.requests.borrow().is_empty());
    let pending = queue
        .drain_next()
        .expect("pending input retained")
        .into_input();
    fixture
        .runtime
        .run_turn_in_batch_with_steering(
            pending,
            None,
            &RunContext::detached(),
            &mut |_| {},
            &mut || queue.drain_steering(),
        )
        .expect("caller supplies fresh token");
    assert_eq!(fixture.requests.borrow().len(), 1);
    assert_eq!(
        users(&fixture.runtime.session().messages),
        ["cancelled root", "pending"]
    );
    assert!(context.is_cancelled());
    canonical(&mut fixture);
}

#[test]
fn automatic_verification_finishes_before_steering_is_taken() {
    let requests = Rc::new(RefCell::new(Vec::new()));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let mut fixture = Fixture {
        runtime: ConversationRuntime::new_with_features(
            Session::new(),
            ScriptedApi {
                replies: vec![
                    Ok(vec![
                        AssistantEvent::ToolUse {
                            id: "edit".into(),
                            name: "write_file".into(),
                            input: "fake edit".into(),
                        },
                        AssistantEvent::MessageStop,
                    ]),
                    Ok(text("done")),
                ]
                .into(),
                requests: requests.clone(),
            },
            Tools {
                calls: calls.clone(),
                cancel: None,
            },
            PermissionPolicy::new(PermissionMode::WorkspaceWrite)
                .with_tool_requirement("write_file", PermissionMode::WorkspaceWrite),
            vec![],
            runtime::RuntimeFeatureConfig::default().with_verification_command("exit 1"),
        ),
        requests,
        calls,
    };
    let verified = Cell::new(false);
    let mut queue = RunQueue::default();
    queue.enqueue_steering("steer after verification");
    fixture
        .runtime
        .run_turn_in_batch_with_steering(
            "root",
            None,
            &RunContext::detached(),
            &mut |event| {
                if let AgentEvent::VerificationEnd {
                    command,
                    success,
                    output,
                } = event
                {
                    assert_eq!(command, "exit 1");
                    assert!(!success);
                    assert!(output.starts_with("Automatic verification failed after edits."));
                    verified.set(true);
                }
            },
            &mut || {
                assert!(verified.get(), "verification event must precede polling");
                queue.drain_steering()
            },
        )
        .expect("steering after failed automatic verification");
    let requests = fixture.requests.borrow();
    let next_users = users(&requests[1]);
    assert_eq!(next_users.len(), 3);
    assert!(next_users[1].starts_with("Automatic verification failed after edits."));
    assert_eq!(next_users[2], "steer after verification");
    drop(requests);
    canonical(&mut fixture);
}

#[test]
fn legacy_queue_still_runs_steering_as_a_separate_turn_after_root_completion() {
    let mut fixture = fixture(
        vec![
            Ok(tool_batch()),
            Ok(text("root complete")),
            Ok(text("steering complete")),
        ],
        None,
    );
    let mut queue = RunQueue::default();
    queue.enqueue_steering("later");
    let mut events = Vec::new();
    let summaries = fixture
        .runtime
        .run_turn_with_queue(
            "root",
            None,
            &mut queue,
            &RunContext::detached(),
            &mut |e| events.push(e),
        )
        .expect("legacy queue");
    assert_eq!(summaries.len(), 2);
    assert_eq!(summaries[0].iterations, 2);
    assert_eq!(summaries[1].iterations, 1);
    let requests = fixture.requests.borrow();
    assert_eq!(users(&requests[1]), ["root"]);
    assert_eq!(users(&requests[2]), ["root", "later"]);
    assert_eq!(
        lifecycle(&events),
        [
            "agent_start",
            "turn_start",
            "turn_end",
            "agent_end",
            "agent_start",
            "turn_start",
            "turn_end",
            "agent_end",
            "settled"
        ]
    );
    drop(requests);
    canonical(&mut fixture);
}
