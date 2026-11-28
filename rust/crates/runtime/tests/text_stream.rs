use std::cell::Cell;
use std::rc::Rc;

use runtime::{
    AgentEvent, ApiClient, ApiRequest, AssistantEvent, ContentBlock, ConversationRuntime,
    RunContext, RuntimeError, Session, ToolError, ToolExecutor,
};

fn conversation<C: ApiClient>(api: C) -> ConversationRuntime<C, NoTools> {
    ConversationRuntime::new(
        Session::new(),
        api,
        NoTools,
        runtime::PermissionPolicy::new(runtime::PermissionMode::ReadOnly),
        vec![],
    )
}

struct NoTools;
impl ToolExecutor for NoTools {
    fn execute(&mut self, _: &str, _: &str) -> Result<String, ToolError> {
        panic!("text-only response cannot execute tools")
    }
}

struct LiveText {
    completed: Rc<Cell<bool>>,
    fail: bool,
}
impl ApiClient for LiveText {
    fn stream(&mut self, _: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
        panic!("Runtime must use the streaming callback entry point")
    }
    fn stream_with_text_events(
        &mut self,
        _: ApiRequest,
        context: &RunContext,
        on_text: &mut dyn FnMut(&str),
    ) -> Result<Vec<AssistantEvent>, RuntimeError> {
        on_text("hello ");
        on_text("");
        if self.fail || context.is_cancelled() {
            return Err(RuntimeError::new("partial stream failed or cancelled"));
        }
        on_text("世界\n\u{2028}\u{2029}");
        self.completed.set(true);
        Ok(vec![
            AssistantEvent::TextDelta("hello ".into()),
            AssistantEvent::TextDelta("世界\n\u{2028}\u{2029}".into()),
            AssistantEvent::MessageStop,
        ])
    }
}

#[test]
fn runtime_emits_live_fragments_once_before_completion_and_preserves_full_message() {
    let completed = Rc::new(Cell::new(false));
    let mut runtime = conversation(LiveText {
        completed: completed.clone(),
        fail: false,
    });
    let mut events = Vec::new();
    runtime
        .run_turn_in_batch("question", None, &RunContext::detached(), &mut |event| {
            if matches!(event, AgentEvent::TextDelta(_)) {
                assert!(
                    !completed.get(),
                    "fragment must arrive before provider returns"
                );
            }
            events.push(event);
        })
        .expect("response");
    let fragments: Vec<_> = events
        .iter()
        .filter_map(|event| {
            if let AgentEvent::TextDelta(text) = event {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(fragments, ["hello ", "世界\n\u{2028}\u{2029}"]);
    assert_eq!(
        runtime.session().messages[1].blocks,
        vec![ContentBlock::Text {
            text: fragments.concat()
        }]
    );
    assert_eq!(
        runtime
            .session_tree()
            .restore_session()
            .expect("canonical tree")
            .messages,
        runtime.session().messages
    );
}

#[test]
fn failed_or_cancelled_preview_is_not_promoted_into_canonical_history() {
    for cancel in [false, true] {
        let context = RunContext::detached();
        let mut runtime = conversation(LiveText {
            completed: Rc::new(Cell::new(false)),
            fail: !cancel,
        });
        let mut fragments = Vec::new();
        let mut ends = 0;
        assert!(runtime
            .run_turn_in_batch("question", None, &context, &mut |event| {
                if let AgentEvent::TextDelta(text) = event {
                    fragments.push(text);
                    if cancel {
                        context.cancel();
                    }
                } else if matches!(event, AgentEvent::AgentEnd) {
                    ends += 1;
                }
            })
            .is_err());
        assert_eq!(fragments, ["hello "]);
        assert_eq!(ends, 1);
        assert_eq!(
            runtime.session().messages.len(),
            1,
            "only recorded user message, no fake assistant"
        );
        assert_eq!(
            runtime
                .session_tree()
                .restore_session()
                .expect("valid partial tree")
                .messages,
            runtime.session().messages
        );
    }
}

struct LegacyText;
impl ApiClient for LegacyText {
    fn stream(&mut self, _: ApiRequest) -> Result<Vec<AssistantEvent>, RuntimeError> {
        Ok(vec![
            AssistantEvent::TextDelta("one".into()),
            AssistantEvent::TextDelta("two".into()),
            AssistantEvent::MessageStop,
        ])
    }
}

#[test]
fn legacy_provider_default_adapter_replays_fragments_without_duplicate_merged_text() {
    let mut runtime = conversation(LegacyText);
    let mut fragments = Vec::new();
    runtime
        .run_turn_in_batch("question", None, &RunContext::detached(), &mut |event| {
            if let AgentEvent::TextDelta(text) = event {
                fragments.push(text);
            }
        })
        .expect("legacy provider works");
    assert_eq!(fragments, ["one", "two"]);
    assert_eq!(
        runtime.session().messages[1].blocks,
        vec![ContentBlock::Text {
            text: "onetwo".into()
        }]
    );
}
