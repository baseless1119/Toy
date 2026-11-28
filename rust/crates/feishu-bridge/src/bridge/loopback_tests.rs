use serde_json::{json, Value};

use super::*;
use crate::session_map::SessionStore;
use crate::test_support::http::{accept, answer, frame, json_answer, listener, read_request, WAIT};
use crate::test_support::Project;

fn bridge(
    project: &Project,
    provider: String,
    lark: String,
) -> (tokio::runtime::Runtime, Arc<Bridge>, mpsc::Receiver<Job>) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (tx, rx) = mpsc::channel();
    let client = LarkClient::builder(
        &format!(
            "fixture-{}",
            project.0.file_name().unwrap().to_string_lossy()
        ),
        "not-a-real-secret",
    )
    .with_open_base_url(lark)
    .with_req_timeout(Some(1.0))
    .build();
    let bridge = Arc::new(Bridge::new(
        Arc::new(client),
        Arc::new(FeishuConfig {
            app_id: "fixture".into(),
            app_secret: "fixture".into(),
            allow_open_ids: vec!["fixture-user".into()],
            allow_danger_full_access: true,
            ..FeishuConfig::default()
        }),
        Arc::new(GuiSettings {
            base_url: provider,
            token: "not-a-real-credential".into(),
            protocol: api::ApiProtocol::Anthropic,
            inject_file: String::new(),
            ..GuiSettings::default()
        }),
        project.0.clone(),
        tx,
        runtime.handle().clone(),
    ));
    (runtime, bridge, rx)
}
fn incoming(text: &str) -> IncomingMessage {
    IncomingMessage {
        chat_id: "chat".into(),
        open_id: "fixture-user".into(),
        sender_type: "user".into(),
        message_type: "text".into(),
        content: json!({"text":text}).to_string(),
        mention_keys: vec![],
    }
}

#[test]
fn new_and_turn_enqueue_in_fifo_without_switching_route_in_callback() {
    let project = Project::new();
    let mut owner = project.owner();
    let (old, _) = owner.for_chat("chat").unwrap();
    let (runtime, bridge, rx) = bridge(
        &project,
        "http://127.0.0.1:1".into(),
        "http://127.0.0.1:1".into(),
    );
    runtime.block_on(bridge.handle_message(incoming("/new")));
    runtime.block_on(bridge.handle_message(incoming("queued after new")));
    assert!(matches!(rx.recv_timeout(WAIT).unwrap(), Job::New { chat_id } if chat_id == "chat"));
    assert!(
        matches!(rx.recv_timeout(WAIT).unwrap(), Job::Turn { chat_id, text }
        if chat_id == "chat" && text == "queued after new")
    );
    assert_eq!(owner.for_chat("chat").unwrap().0, old);
    assert_eq!(
        SessionStore::load(Some(project.map_path()))
            .unwrap()
            .get("chat"),
        Some(old.as_str())
    );
    assert!(rx.try_recv().is_err());
}

#[test]
fn denied_senders_cannot_enqueue_turns_or_new_sessions() {
    for variant in 0..3 {
        let project = Project::new();
        let (lark_listener, lark_url) = listener();
        let server = std::thread::spawn(move || {
            let mut replies = Vec::new();
            for _ in 0..6 {
                let mut stream = accept(&lark_listener);
                let body = read_request(&stream);
                if body.get("receive_id").is_some() {
                    replies.push(body);
                    json_answer(&mut stream, &json!({"code":999,"msg":"fixture rejected"}));
                    if replies.len() == 2 {
                        return replies;
                    }
                } else {
                    json_answer(
                        &mut stream,
                        &json!({"code":0,"msg":"ok","expire":7200,
                        "app_access_token":"fixture-app-token","tenant_access_token":"fixture-tenant-token"}),
                    );
                }
            }
            panic!("both denial replies required");
        });
        let (runtime, mut bridge, rx) = bridge(&project, "http://127.0.0.1:1".into(), lark_url);
        let config = Arc::make_mut(&mut Arc::get_mut(&mut bridge).unwrap().config);
        match variant {
            0 => config.allow_open_ids.clear(),
            1 => config.allow_danger_full_access = false,
            _ => config.allow_open_ids = vec!["another-user".into()],
        }
        runtime.block_on(bridge.handle_message(incoming("/new")));
        runtime.block_on(bridge.handle_message(incoming("must not reach provider")));
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        assert!(!project.map_path().exists());
        for reply in server.join().unwrap() {
            let content: Value = serde_json::from_str(reply["content"].as_str().unwrap()).unwrap();
            assert_eq!(content["text"], "无权限");
        }
    }
}

fn run_host_turn(save_failure: bool) {
    let project = Project::new();
    let mut owner = project.owner();
    let (id, _) = owner.for_chat("chat").unwrap();
    if save_failure {
        std::fs::remove_file(project.export(&id)).unwrap();
        std::fs::create_dir(project.export(&id)).unwrap();
    }
    let (provider_listener, provider_url) = listener();
    let provider = std::thread::spawn(move || {
        let mut stream = accept(&provider_listener);
        let request = read_request(&stream);
        let body = frame(
            &json!({"type":"content_block_start","index":0,"content_block":{
                "type":"text","text":"provider answer"
            }}),
        ) + if save_failure {
            ""
        } else {
            "data: {\"type\":\"message_stop\"}\n\n"
        };
        answer(&mut stream, &body, save_failure);
        request
    });
    let (lark_listener, lark_url) = listener();
    let root = project.0.clone();
    let session_id = id.clone();
    let lark = std::thread::spawn(move || {
        // The SDK may request app and/or tenant tokens before message creation.
        for _ in 0..3 {
            let mut stream = accept(&lark_listener);
            let body = read_request(&stream);
            if body.get("receive_id").is_some() {
                let (saved, _) = runtime::load_session_state(&root, &session_id)
                    .expect("checkpoint BEFORE reply");
                assert_eq!(
                    saved
                        .messages
                        .iter()
                        .filter(|message| message.role == MessageRole::User)
                        .count(),
                    1
                );
                json_answer(
                    &mut stream,
                    &json!({"code":999,"msg":"fixture delivery rejected"}),
                );
                return body;
            }
            json_answer(
                &mut stream,
                &json!({"code":0,"msg":"ok","expire":7200,
                "app_access_token":"fixture-app-token","tenant_access_token":"fixture-tenant-token"}),
            );
        }
        panic!("message request not received");
    });
    let (_runtime, bridge, _) = bridge(&project, provider_url, lark_url);
    let (done_tx, done_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        bridge.run_job(
            Job::Turn {
                chat_id: "chat".into(),
                text: "host root".into(),
            },
            &mut owner,
        );
        done_tx.send(owner).unwrap();
    });
    let mut owner = done_rx
        .recv_timeout(WAIT)
        .expect("host finished before deadline");
    worker.join().unwrap();
    let provider_request = provider.join().unwrap();
    assert_eq!(provider_request["messages"].as_array().unwrap().len(), 1);
    let reply = lark.join().unwrap();
    let content: Value = serde_json::from_str(reply["content"].as_str().unwrap()).unwrap();
    let text = content["text"].as_str().unwrap();
    if save_failure {
        assert!(text.contains("保存会话"));
        assert!(text.contains("运行错误"));
        assert!(!text.contains("provider answer"));
        let (_, cached) = owner.for_chat("chat").unwrap();
        assert_eq!(cached.restore_session().unwrap().messages.len(), 1);
        std::fs::remove_dir(project.export(&id)).unwrap();
        owner
            .new_session("chat")
            .expect("retry checkpoint then new");
    } else {
        assert_eq!(text, "provider answer");
    }
    let (saved, _) = runtime::load_session_state(&project.0, &id).unwrap();
    assert_eq!(
        saved
            .messages
            .iter()
            .filter(|message| message.role == MessageRole::User)
            .count(),
        1
    );
    assert_eq!(saved.messages.len(), if save_failure { 1 } else { 2 });
}

#[test]
fn reply_delivery_failure_never_reruns_provider_or_reconstructs_history() {
    run_host_turn(false);
}

#[test]
fn save_failure_wins_over_runtime_error_and_remains_available_to_the_owner() {
    run_host_turn(true);
}
