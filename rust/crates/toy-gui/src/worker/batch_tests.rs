use super::*;
use crate::test_support::Project;
use runtime::{
    ApiClient, ApiRequest, AssistantEvent, ContentBlock, MessageRole, RunContext, RuntimeError,
    Session, StaticToolExecutor,
};

struct Script<F>(F);
impl<F: FnMut(ApiRequest, &RunContext) -> Result<Vec<AssistantEvent>, RuntimeError>> ApiClient
    for Script<F>
{
    fn stream(&mut self, request: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
        self.stream_with_context(request, &RunContext::detached())
    }
    fn stream_with_context(
        &mut self,
        request: ApiRequest,
        context: &RunContext,
    ) -> Result<Vec<AssistantEvent>, RuntimeError> {
        (self.0)(request, context)
    }
}
struct Deny;
impl runtime::PermissionPrompter for Deny {
    fn decide(&mut self, _: &runtime::PermissionRequest) -> runtime::PermissionPromptDecision {
        panic!("fixture must not require approval")
    }
}
fn request(project: &Project) -> TurnRequest {
    TurnRequest {
        project_root: project.0.clone(),
        session_id: "batch".into(),
        tree: SessionTree::from_linear_session(&Session::new()),
        settings: Settings::default(),
        permission_mode: PermissionMode::DangerFullAccess,
        user_input: "root".into(),
    }
}
fn control() -> TurnControl {
    TurnControl::new(Arc::new(AtomicBool::new(false)))
}
fn answer(text: &str) -> Vec<AssistantEvent> {
    vec![
        AssistantEvent::TextDelta(text.into()),
        AssistantEvent::MessageStop,
    ]
}
fn users(request: &ApiRequest) -> Vec<String> {
    request
        .messages
        .iter()
        .filter(|message| message.role == MessageRole::User)
        .map(|message| {
            message
                .blocks
                .iter()
                .filter_map(|block| {
                    if let ContentBlock::Text { text } = block {
                        Some(text.as_str())
                    } else {
                        None
                    }
                })
                .collect::<String>()
        })
        .collect()
}
fn conversation<F: FnMut(ApiRequest, &RunContext) -> Result<Vec<AssistantEvent>, RuntimeError>>(
    script: F,
) -> ConversationRuntime<Script<F>, StaticToolExecutor> {
    ConversationRuntime::new(
        Session::new(),
        Script(script),
        StaticToolExecutor::new().register("echo", |_| Ok("payload".repeat(5_000))),
        permission_policy(PermissionMode::DangerFullAccess),
        vec![],
    )
}
fn events(rx: &mpsc::Receiver<UiEvent>) -> Vec<UiEvent> {
    rx.try_iter().collect()
}
fn assert_settled(events: &[UiEvent], owners: usize) {
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, UiEvent::Agent(runtime::AgentEvent::AgentStart)))
            .count(),
        owners
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, UiEvent::Agent(runtime::AgentEvent::AgentEnd)))
            .count(),
        owners
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, UiEvent::Agent(runtime::AgentEvent::AgentSettled)))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, UiEvent::SessionFinished { .. }))
            .count(),
        1
    );
    assert!(matches!(
        events[events.len() - 2],
        UiEvent::Agent(runtime::AgentEvent::AgentSettled)
    ));
    assert!(matches!(
        events.last(),
        Some(UiEvent::SessionFinished { .. })
    ));
}
fn assert_saved<C: ApiClient>(
    conversation: &ConversationRuntime<C, StaticToolExecutor>,
    project: &Project,
) {
    let (session, tree) =
        runtime::load_session_state(&project.0, "batch").expect("saved canonical tree");
    assert_eq!(session.messages, conversation.session().messages);
    assert_eq!(tree, *conversation.session_tree());
}

#[test]
fn setup_failure_discards_accepted_pending_inputs_without_inventing_runtime_history() {
    let project = Project::new();
    let mut request = request(&project);
    request.settings.inject_file = "\0".into();
    let control = control();
    let id = control
        .enqueue("never executed".into(), InputKind::Steering)
        .unwrap();
    let (tx, rx) = mpsc::channel();
    spawn_turn(request, tx, control.clone());
    let discarded = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    assert!(matches!(discarded, UiEvent::InputsDiscarded { ids, .. } if ids == [id]));
    let final_event = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    assert!(matches!(
        final_event,
        UiEvent::SessionFinished {
            error: Some(_),
            save_error: None,
            ..
        }
    ));
    assert_eq!(
        runtime::load_session_state(&project.0, "batch")
            .unwrap()
            .0
            .messages
            .len(),
        0
    );
    assert!(control
        .enqueue("rejected".into(), InputKind::Steering)
        .is_err());
}

#[test]
fn fifo_one_per_iteration_then_follow_up_and_one_settlement() {
    let project = Project::new();
    let request = request(&project);
    let control = control();
    let ids: Vec<_> = ["one", "two", "three"]
        .into_iter()
        .map(|text| control.enqueue(text.into(), InputKind::Steering).unwrap())
        .collect();
    let follow = control
        .enqueue("follow".into(), InputKind::FollowUp)
        .unwrap();
    let mut call = 0;
    let mut conversation = conversation(|request, _| {
        let expected: &[&str] = match call {
            0 => &["root"],
            1 => &["root", "one"],
            2 => &["root", "one", "two"],
            3 => &["root", "one", "two", "three"],
            4 => &["root", "one", "two", "three", "follow"],
            _ => panic!("extra provider call"),
        };
        assert_eq!(users(&request), expected);
        call += 1;
        Ok(answer("answer"))
    });
    let (tx, rx) = mpsc::channel();
    run_batch(&mut conversation, &request, &tx, &control, &mut Deny);
    let events = events(&rx);
    assert_settled(&events, 2);
    let recorded: Vec<_> = events
        .iter()
        .filter_map(|event| {
            if let UiEvent::InputRecorded { id, owner } = event {
                assert_eq!(*owner, 0);
                Some(*id)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(recorded, ids);
    assert!(events.iter().any(|event| matches!(event, UiEvent::OwnerFinished { id, incorporated, error: None, save_error: None, .. } if *id == 0 && incorporated == &ids)));
    assert!(events.iter().any(|event| matches!(event, UiEvent::OwnerFinished { id, incorporated, error: None, .. } if *id == follow && incorporated.is_empty())));
    assert_saved(&conversation, &project);
}

#[test]
fn steering_into_follow_up_correlates_to_current_owner_not_batch_root() {
    let project = Project::new();
    let request = request(&project);
    let control = control();
    let follow = control
        .enqueue("follow".into(), InputKind::FollowUp)
        .unwrap();
    let mut steer = 0;
    let mut call = 0;
    let mut conversation = conversation(|request, _| {
        if call == 1 {
            assert_eq!(users(&request), ["root", "follow"]);
            steer = control
                .enqueue("inside follow".into(), InputKind::Steering)
                .unwrap();
        }
        if call == 2 {
            assert_eq!(users(&request), ["root", "follow", "inside follow"]);
        }
        assert!(call < 3);
        call += 1;
        Ok(answer("answer"))
    });
    let (tx, rx) = mpsc::channel();
    run_batch(&mut conversation, &request, &tx, &control, &mut Deny);
    let events = events(&rx);
    assert_settled(&events, 2);
    assert!(events.iter().any(|event| matches!(event, UiEvent::InputRecorded { id, owner } if *id == 2 && *owner == follow)));
    assert!(events.iter().any(|event| matches!(event, UiEvent::OwnerFinished { id, incorporated, .. } if *id == follow && incorporated == &[2])));
    assert_saved(&conversation, &project);
}

#[test]
fn cancellation_after_transfer_saves_once_and_next_owner_has_fresh_context() {
    let project = Project::new();
    let request = request(&project);
    let control = control();
    let root_token = control.token().unwrap();
    let steer = control
        .enqueue("taken".into(), InputKind::Steering)
        .unwrap();
    let follow = control
        .enqueue("follow".into(), InputKind::FollowUp)
        .unwrap();
    let mut call = 0;
    let mut conversation = conversation(|request, context| {
        call += 1;
        match call {
            1 => Ok(answer("first")),
            2 => {
                assert_eq!(users(&request), ["root", "taken"]);
                context.cancel();
                Err(RuntimeError::new("provider stopped"))
            }
            3 => {
                assert_eq!(users(&request), ["root", "taken", "follow"]);
                assert!(!context.is_cancelled());
                assert!(!Arc::ptr_eq(&root_token, &control.token().unwrap()));
                Ok(answer("fresh answer"))
            }
            _ => panic!("transferred input was retried"),
        }
    });
    let (tx, rx) = mpsc::channel();
    run_batch(&mut conversation, &request, &tx, &control, &mut Deny);
    let events = events(&rx);
    assert_settled(&events, 2);
    assert!(events.iter().any(|event| matches!(event, UiEvent::OwnerFinished { id: 0, incorporated, error: Some(_), save_error: None, .. } if incorporated == &[steer])));
    assert!(events.iter().any(
        |event| matches!(event, UiEvent::OwnerFinished { id, error: None, .. } if *id == follow)
    ));
    assert_saved(&conversation, &project);
}

#[test]
fn interrupt_drops_only_unconsumed_inputs_and_saves_transferred_history() {
    let project = Project::new();
    let request = request(&project);
    let control = control();
    let steer = control
        .enqueue("taken".into(), InputKind::Steering)
        .unwrap();
    let follow = control
        .enqueue("never".into(), InputKind::FollowUp)
        .unwrap();
    let mut call = 0;
    let mut conversation = conversation(|_, context| {
        call += 1;
        assert!(call <= 2);
        if call == 2 {
            assert_eq!(control.interrupt().unwrap(), [follow]);
            assert!(context.is_cancelled());
        }
        Ok(answer("answer"))
    });
    let (tx, rx) = mpsc::channel();
    run_batch(&mut conversation, &request, &tx, &control, &mut Deny);
    let events = events(&rx);
    assert_settled(&events, 1);
    assert!(events.iter().any(|event| matches!(event, UiEvent::OwnerFinished { incorporated, error: Some(_), .. } if incorporated == &[steer])));
    let canonical = ApiRequest {
        messages: conversation.session().messages.clone(),
        system_prompt: vec![],
    };
    assert_eq!(users(&canonical), ["root", "taken"]);
    assert_saved(&conversation, &project);
}

#[test]
fn unpolled_budget_exhausted_steering_falls_back_to_an_independent_owner() {
    let project = Project::new();
    let request = request(&project);
    let control = control();
    let steer = control.enqueue("late".into(), InputKind::Steering).unwrap();
    let mut call = 0;
    let mut conversation = conversation(|request, _| {
        call += 1;
        assert!(call <= 2);
        if call == 2 {
            assert_eq!(users(&request), ["root", "late"]);
        }
        Ok(answer("answer"))
    })
    .with_max_iterations(1);
    let (tx, rx) = mpsc::channel();
    run_batch(&mut conversation, &request, &tx, &control, &mut Deny);
    let events = events(&rx);
    assert_settled(&events, 2);
    assert!(!events
        .iter()
        .any(|event| matches!(event, UiEvent::InputRecorded { .. })));
    assert!(events.iter().any(|event| matches!(event, UiEvent::OwnerFinished { id, incorporated, .. } if *id == steer && incorporated.is_empty())));
    assert_saved(&conversation, &project);
}

#[test]
fn provider_error_keeps_transferred_canonical_input_without_replay() {
    let project = Project::new();
    let request = request(&project);
    let control = control();
    let steer = control
        .enqueue("taken".into(), InputKind::Steering)
        .unwrap();
    let mut call = 0;
    let mut conversation = conversation(|_, _| {
        call += 1;
        match call {
            1 => Ok(answer("first")),
            2 => Err(RuntimeError::new("fixture provider failure")),
            _ => panic!("unexpected replay"),
        }
    });
    let (tx, rx) = mpsc::channel();
    run_batch(&mut conversation, &request, &tx, &control, &mut Deny);
    let events = events(&rx);
    assert_settled(&events, 1);
    assert!(events
        .iter()
        .any(|event| matches!(event, UiEvent::InputRecorded { id, owner: 0 } if *id == steer)));
    assert!(events.iter().any(|event| matches!(event, UiEvent::OwnerFinished { error: Some(error), save_error: None, .. } if error.contains("fixture provider failure"))));
    assert_eq!(conversation.session().messages.len(), 3);
    assert_saved(&conversation, &project);
}

#[test]
fn failed_export_freezes_failure_but_later_owner_can_save_the_same_runtime() {
    let project = Project::new();
    let request = request(&project);
    let control = control();
    let follow = control
        .enqueue("follow".into(), InputKind::FollowUp)
        .unwrap();
    let export = runtime::sessions_dir(&project.0).join("batch.json");
    std::fs::create_dir_all(&export).unwrap();
    let mut call = 0;
    let mut conversation = conversation(|request, _| {
        call += 1;
        assert!(call <= 2);
        if call == 2 {
            assert_eq!(users(&request), ["root", "follow"]);
            assert_eq!(
                runtime::load_session_state(&project.0, "batch")
                    .unwrap()
                    .0
                    .messages
                    .len(),
                2,
                "tree committed before export error"
            );
            std::fs::remove_dir(&export).unwrap();
        }
        Ok(answer("answer"))
    });
    let (tx, rx) = mpsc::channel();
    run_batch(&mut conversation, &request, &tx, &control, &mut Deny);
    let events = events(&rx);
    assert_settled(&events, 2);
    assert!(events.iter().any(|event| matches!(
        event,
        UiEvent::OwnerFinished {
            id: 0,
            error: Some(_),
            save_error: Some(_),
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(event, UiEvent::OwnerFinished { id, error: None, save_error: None, .. } if *id == follow)));
    assert!(matches!(
        events.last(),
        Some(UiEvent::SessionFinished {
            save_error: None,
            ..
        })
    ));
    assert_saved(&conversation, &project);
}

#[test]
fn lost_ui_receiver_after_transfer_still_saves_and_does_not_run_pending_follow_up() {
    let project = Project::new();
    let request = request(&project);
    let control = control();
    control
        .enqueue("taken".into(), InputKind::Steering)
        .unwrap();
    control
        .enqueue("never".into(), InputKind::FollowUp)
        .unwrap();
    let (tx, rx) = mpsc::channel();
    let mut receiver = Some(rx);
    let mut call = 0;
    let mut conversation = conversation(|_, _| {
        call += 1;
        assert!(call <= 2);
        if call == 2 {
            drop(receiver.take());
        }
        Ok(answer("answer"))
    });
    run_batch(&mut conversation, &request, &tx, &control, &mut Deny);
    let canonical = ApiRequest {
        messages: conversation.session().messages.clone(),
        system_prompt: vec![],
    };
    assert_eq!(users(&canonical), ["root", "taken"]);
    assert!(control
        .enqueue("closed".into(), InputKind::Steering)
        .is_err());
    assert_saved(&conversation, &project);
}

#[test]
fn complete_multi_tool_exchange_precedes_injection_and_keeps_real_ids_and_payloads() {
    let project = Project::new();
    let request = request(&project);
    let control = control();
    let steer = control
        .enqueue("after tools".into(), InputKind::Steering)
        .unwrap();
    let mut call = 0;
    let mut conversation = conversation(|request, _| {
        call += 1;
        if call == 1 {
            return Ok(vec![
                AssistantEvent::ToolUse {
                    id: "actual-one".into(),
                    name: "echo".into(),
                    input: "{}".into(),
                },
                AssistantEvent::ToolUse {
                    id: "actual-two".into(),
                    name: "echo".into(),
                    input: "{}".into(),
                },
                AssistantEvent::MessageStop,
            ]);
        }
        assert_eq!(call, 2);
        assert_eq!(users(&request), ["root", "after tools"]);
        let results: Vec<_> = request
            .messages
            .iter()
            .flat_map(|message| &message.blocks)
            .filter_map(|block| {
                if let ContentBlock::ToolResult {
                    tool_use_id,
                    output,
                    ..
                } = block
                {
                    assert_eq!(output, &"payload".repeat(5_000));
                    Some(tool_use_id.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(results, ["actual-one", "actual-two"]);
        assert!(
            matches!(request.messages.last().unwrap().blocks[0], ContentBlock::Text { ref text } if text == "after tools")
        );
        Ok(answer("done"))
    });
    let (tx, rx) = mpsc::channel();
    run_batch(&mut conversation, &request, &tx, &control, &mut Deny);
    let events = events(&rx);
    assert_settled(&events, 1);
    assert!(events.iter().any(|event| matches!(event, UiEvent::OwnerFinished { incorporated, error: None, .. } if incorporated == &[steer])));
    assert_saved(&conversation, &project);
}
