use super::*;
use crate::test_support::Project;
use crate::worker::{run_batch, TurnRequest, UiEvent};
use runtime::{
    ApiClient, ApiRequest, AssistantEvent, ConversationRuntime, PermissionMode, RuntimeError,
    Session, SessionTree, StaticToolExecutor,
};
use std::sync::mpsc;

struct PoisonClient {
    control: TurnControl,
    calls: usize,
}
impl ApiClient for PoisonClient {
    fn stream(&mut self, _: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
        self.calls += 1;
        assert!(self.calls <= 2, "no replay after observation failure");
        if self.calls == 2 {
            let control = self.control.clone();
            assert!(std::thread::spawn(move || {
                let _guard = control.0.lock().unwrap();
                panic!("poison after transfer");
            })
            .join()
            .is_err());
        }
        Ok(vec![
            AssistantEvent::TextDelta("answer".into()),
            AssistantEvent::MessageStop,
        ])
    }
}
struct Deny;
impl runtime::PermissionPrompter for Deny {
    fn decide(&mut self, _: &runtime::PermissionRequest) -> runtime::PermissionPromptDecision {
        panic!("no tools in fixture")
    }
}

#[test]
fn poisoning_after_transfer_still_saves_canonical_tree_and_reports_unknown_receipt_boundary() {
    let project = Project::new();
    let control = control();
    control
        .enqueue("taken".into(), InputKind::Steering)
        .unwrap();
    control
        .enqueue("never".into(), InputKind::FollowUp)
        .unwrap();
    let request = TurnRequest {
        project_root: project.0.clone(),
        session_id: "poison".into(),
        tree: SessionTree::from_linear_session(&Session::new()),
        settings: crate::settings::Settings::default(),
        permission_mode: PermissionMode::ReadOnly,
        user_input: "root".into(),
    };
    let mut conversation = ConversationRuntime::new(
        Session::new(),
        PoisonClient {
            control: control.clone(),
            calls: 0,
        },
        StaticToolExecutor::new(),
        runtime::PermissionPolicy::new(PermissionMode::ReadOnly),
        vec![],
    );
    let (tx, rx) = mpsc::channel();
    run_batch(&mut conversation, &request, &tx, &control, &mut Deny);
    let events: Vec<_> = rx.try_iter().collect();
    let Some(UiEvent::SessionFinished {
        tree: Some(tree),
        error: Some(error),
        save_error: None,
    }) = events.last()
    else {
        panic!("expected saved poison result")
    };
    assert_eq!(error, "GUI input lock poisoned");
    assert_eq!(
        runtime::load_session_state(&project.0, "poison").unwrap().1,
        *tree
    );
    assert_eq!(
        tree.restore_session().unwrap().messages,
        conversation.session().messages
    );
    assert_eq!(conversation.session().messages.len(), 4, "root, complete assistant, transferred user, second complete assistant; no replay or follow-up");
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, UiEvent::InputRecorded { .. })),
        "poisoned metadata cannot claim a confirmed receipt"
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, UiEvent::Agent(runtime::AgentEvent::AgentSettled)))
            .count(),
        1
    );
}
