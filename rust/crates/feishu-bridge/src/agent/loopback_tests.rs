use std::sync::mpsc;

use serde_json::json;

use super::*;
use crate::test_support::{rich_tree, Project};

use crate::test_support::http::{accept, answer, frame, listener, read_request, WAIT};
fn request(project: &Project, id: &str, tree: SessionTree, url: String) -> TurnRequest {
    TurnRequest {
        project_root: project.0.clone(),
        session_id: id.into(),
        tree,
        settings: GuiSettings {
            base_url: url,
            token: "fixture-not-a-real-credential".into(),
            protocol: api::ApiProtocol::Anthropic,
            model: "host-fixture-model".into(),
            inject_file: String::new(),
            ..GuiSettings::default()
        },
        user_input: "loopback root".into(),
    }
}
fn execute(request: TurnRequest) -> TurnOutcome {
    let (tx, rx) = mpsc::channel();
    let handle = spawn_turn(request, tx, Arc::new(Mutex::new(Progress::new())));
    let outcome = rx.recv_timeout(WAIT).expect("turn before deadline");
    handle.join().expect("complete cleanup");
    assert!(rx.try_recv().is_err());
    outcome
}

#[test]
fn real_provider_and_read_file_keep_full_tree_and_host_model_after_restart() {
    let project = Project::new();
    let file = project.0.join("fixture.txt");
    std::fs::write(&file, "real local tool output").unwrap();
    let mut owner = project.owner();
    let (id, _) = owner.for_chat("chat").unwrap();
    let (tree, old_tip, original) = rich_tree();
    owner.checkpoint(&id, tree).unwrap();
    std::fs::remove_file(project.export(&id)).unwrap();
    let (_, tree) = project.owner().for_chat("chat").unwrap();
    let before = tree.restore_session().unwrap();
    let (listener, url) = listener();
    let server = std::thread::spawn(move || {
        let mut stream = accept(&listener);
        let first = read_request(&stream);
        assert_eq!(first["model"], "host-fixture-model");
        let input = json!({"path":file.to_string_lossy()});
        let body = frame(
            &json!({"type":"content_block_start","index":0,"content_block":{
                "type":"tool_use","id":"feishu-real-id","name":"read_file","input":input
            }}),
        ) + &frame(&json!({"type":"content_block_stop","index":0}))
            + &frame(&json!({"type":"message_stop"}));
        answer(&mut stream, &body, false);
        drop(stream);
        let mut stream = accept(&listener);
        let second = read_request(&stream);
        assert_eq!(second["model"], "host-fixture-model");
        let blocks = second["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|message| message["content"].as_array().unwrap())
            .collect::<Vec<_>>();
        assert!(blocks.iter().any(|block| block["type"] == "tool_result"
            && block["tool_use_id"] == "feishu-real-id"
            && block["content"]
                .to_string()
                .contains("real local tool output")));
        let body = frame(
            &json!({"type":"content_block_start","index":0,"content_block":{
                "type":"text","text":"loopback answer"
            }}),
        ) + &frame(&json!({"type":"content_block_stop","index":0}))
            + &frame(&json!({"type":"message_stop"}));
        answer(&mut stream, &body, false);
        first
    });
    let outcome = execute(request(&project, &id, tree, url));
    assert!(outcome.error.is_none(), "{:?}", outcome.error);
    let first = server.join().unwrap();
    assert!(first["messages"].to_string().contains("edited context"));
    assert!(!first["messages"].to_string().contains("original question"));
    let saved = owner.checkpoint(&id, outcome.tree).unwrap();
    assert_eq!(saved.archived, before.archived);
    assert_eq!(saved.meta.title, before.meta.title);
    assert_eq!(
        saved
            .messages
            .iter()
            .filter(|message| message.role == MessageRole::User)
            .count(),
        before
            .messages
            .iter()
            .filter(|message| message.role == MessageRole::User)
            .count()
            + 1
    );
    let (_, mut tree) = project.owner().for_chat("chat").unwrap();
    tree.fork(&old_tip).unwrap();
    assert_eq!(tree.restore_session().unwrap().messages, original);
}

#[test]
fn broken_sse_does_not_commit_preview_text_but_error_input_is_saved() {
    let project = Project::new();
    let mut owner = project.owner();
    let (id, tree) = owner.for_chat("chat").unwrap();
    let (listener, url) = listener();
    let server = std::thread::spawn(move || {
        let mut stream = accept(&listener);
        read_request(&stream);
        let body = frame(
            &json!({"type":"content_block_start","index":0,"content_block":{
                "type":"text","text":"uncommitted fragment"
            }}),
        );
        answer(&mut stream, &body, true);
    });
    let outcome = execute(request(&project, &id, tree, url));
    server.join().unwrap();
    assert!(outcome.error.is_some());
    assert!(!outcome
        .tree
        .to_json()
        .unwrap()
        .contains("uncommitted fragment"));
    let saved = owner.checkpoint(&id, outcome.tree).unwrap();
    assert_eq!(
        saved.messages,
        vec![ConversationMessage::user_text("loopback root")]
    );
    assert_eq!(
        project
            .owner()
            .for_chat("chat")
            .unwrap()
            .1
            .restore_session()
            .unwrap(),
        saved
    );
}

#[test]
fn preparation_error_returns_original_tree_without_accepting_a_user_message() {
    let project = Project::new();
    let (tree, _, _) = rich_tree();
    let mut request = request(
        &project,
        "session",
        tree.clone(),
        "http://127.0.0.1:1".into(),
    );
    request.settings.token.clear();
    let outcome = execute(request);
    assert!(outcome.error.unwrap().contains("token"));
    assert_eq!(outcome.tree, tree);
}
