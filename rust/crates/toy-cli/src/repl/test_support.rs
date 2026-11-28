use super::batch::BatchRequest;
use super::control::{Accepted, Controller, Input, InputKind};
use runtime::{
    ApiClient, ApiRequest, AssistantEvent, ContentBlock, ConversationRuntime, MessageRole,
    RunContext, RuntimeError, Session, StaticToolExecutor,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) struct Project(pub PathBuf);
impl Project {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "toy-repl-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    pub fn request(&self) -> BatchRequest {
        BatchRequest {
            session_id: "batch".into(),
            session_path: self.0.join("batch.json"),
            project_root: self.0.clone(),
        }
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
pub(super) struct Script<F>(F);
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
pub(super) fn conversation<
    F: FnMut(ApiRequest, &RunContext) -> Result<Vec<AssistantEvent>, RuntimeError>,
>(
    script: F,
) -> ConversationRuntime<Script<F>, StaticToolExecutor> {
    ConversationRuntime::new(
        Session::new(),
        Script(script),
        StaticToolExecutor::new().register("echo", |_| Ok("payload".repeat(5_000))),
        crate::permission_policy(runtime::PermissionMode::DangerFullAccess),
        vec![],
    )
}
pub(super) fn answer(text: &str) -> Vec<AssistantEvent> {
    vec![
        AssistantEvent::TextDelta(text.into()),
        AssistantEvent::MessageStop,
    ]
}
pub(super) fn users(request: &ApiRequest) -> Vec<String> {
    request
        .messages
        .iter()
        .filter(|m| m.role == MessageRole::User)
        .map(|m| {
            m.blocks
                .iter()
                .filter_map(|b| {
                    if let ContentBlock::Text { text } = b {
                        Some(text.as_str())
                    } else {
                        None
                    }
                })
                .collect()
        })
        .collect()
}
pub(super) fn root(control: &Controller) -> Input {
    let Accepted::Root(input) = control.accept("root".into(), None).unwrap() else {
        panic!("root")
    };
    input
}
pub(super) fn queue(control: &Controller, text: &str, kind: InputKind) -> u64 {
    let Accepted::Queued { id, .. } = control.accept(text.into(), Some(kind)).unwrap() else {
        panic!("queued")
    };
    id
}
pub(super) fn saved<C: ApiClient, T: runtime::ToolExecutor>(
    runtime: &ConversationRuntime<C, T>,
    project: &Project,
) {
    let (session, tree) =
        runtime::load_session_state_from_path(&project.request().session_path).unwrap();
    assert_eq!(&tree, runtime.session_tree());
    assert_eq!(session.messages, runtime.session().messages);
}
pub(super) fn output(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap()
}
