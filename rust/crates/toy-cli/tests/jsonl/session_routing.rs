use super::*;
use runtime::{ContentBlock, ConversationMessage, Session, SessionEntryKind, SessionTree};

pub(super) fn seed(client: &Client, id: &str) -> SessionTree {
    let mut session = Session::new();
    session.messages = vec![
        ConversationMessage::user_text(format!("seed-{id}")),
        ConversationMessage::assistant(vec![ContentBlock::ToolUse {
            id: format!("original-call-{id}"),
            name: "echo".into(),
            input: "{\"text\":\"original\"}".into(),
        }]),
        ConversationMessage::tool_result(
            format!("original-call-{id}"),
            "echo",
            "x".repeat(150_000),
            false,
        ),
        ConversationMessage::assistant(vec![ContentBlock::Text {
            text: "original answer".into(),
        }]),
    ];
    session
        .archived
        .push(ConversationMessage::user_text(format!("archive-{id}")));
    let mut tree = SessionTree::from_linear_session(&session);
    tree.record_model_change("fixture-model");
    let tip = tree.active_entry_id().expect("tip").to_owned();
    tree.append_system_event("unselected branch");
    tree.fork(&tip).expect("select prefix");
    let mut edited = session.messages;
    edited[0] = ConversationMessage::user_text(format!("edited-{id}"));
    tree.replace_active_messages(edited).expect("revision");
    runtime::save_session_state(&client.dir, id, &mut tree).expect("seed tree");
    tree
}

fn server(
    count: usize,
    mut on_request: impl FnMut(usize) + Send + 'static,
) -> (String, std::thread::JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let worker = std::thread::spawn(move || {
        (0..count)
            .map(|index| {
                let mut stream = accept(&listener);
                let request = read_request(&stream);
                on_request(index);
                answer(&mut stream, ANSWER);
                request
            })
            .collect()
    });
    (url, worker)
}

fn send_run(client: &mut Client, batch: &str, session: Option<&str>, prompt: &str) -> Vec<Value> {
    client.send(&json!({"type":"run", "request_id":format!("req-{batch}"), "run_id":batch, "session_id":session, "prompt":prompt}));
    client.settled(batch)
}

fn routed_result(messages: &[Value], id: &str) {
    let response = messages
        .iter()
        .find(|m| m["type"] == "response")
        .expect("response");
    assert_eq!(response["ok"], true, "{messages:?}");
    assert_eq!(response["result"]["session_id"], id);
}

fn retained(before: &SessionTree, after: &SessionTree) {
    let old = serde_json::to_value(before).expect("old tree");
    let new = serde_json::to_value(after).expect("new tree");
    for field in [
        "entries",
        "message_payloads",
        "compactions",
        "context_revisions",
    ] {
        if let Some(entries) = old[field].as_object() {
            for (id, value) in entries {
                assert_eq!(&new[field][id], value, "retained {field}/{id}");
            }
        }
    }
    let mut prefix = after.clone();
    prefix
        .fork(before.active_entry_id().expect("old tip"))
        .expect("restore old branch");
    let restored = prefix.restore_session().expect("old projection");
    let expected = before.restore_session().expect("expected projection");
    assert_eq!(restored.messages, expected.messages);
    assert_eq!(restored.archived, expected.archived);
}

#[test]
fn switches_full_trees_and_omitted_id_tracks_the_selected_session() {
    let (url, worker) = server(4, |_| {});
    let mut client = Client::with_store(&url);
    let a = seed(&client, "a");
    let b = seed(&client, "b");
    std::fs::remove_file(runtime::sessions_dir(&client.dir).join("a.json")).expect("tree-only");
    for (batch, session, expected) in [
        ("a1", Some("a"), "a"),
        ("b1", Some("b"), "b"),
        ("b2", None, "b"),
        ("a2", Some("a"), "a"),
    ] {
        let messages = send_run(&mut client, batch, session, batch);
        assert_lifecycle(&messages, batch, true);
        routed_result(&messages, expected);
    }
    client.finish(true);
    let requests = worker.join().expect("provider");
    let text: Vec<_> = requests
        .iter()
        .map(|request| request["messages"].to_string())
        .collect();
    assert!(text[0].contains("edited-a"));
    assert!(text[0].contains(&"x".repeat(150_000)));
    assert!(text[0].contains("original-call-a"));
    assert!(!text[1].contains("edited-a"));
    assert!(text[1].contains("edited-b"));
    assert!(text[2].contains("b1"));
    assert!(text[3].contains("a1"));
    assert!(!text[3].contains("edited-b"));
    for (id, before) in [("a", a), ("b", b)] {
        let (_, after) = runtime::load_session_state(&client.dir, id).expect("saved tree");
        retained(&before, &after);
        assert_eq!(
            after
                .active_branch()
                .iter()
                .filter(|entry| entry.kind == SessionEntryKind::ModelChange)
                .count(),
            2
        );
    }
}

#[test]
fn rejects_invalid_unknown_and_corrupt_sessions_without_touching_provider_or_export() {
    let (url, worker) = server(1, |_| {});
    let mut client = Client::with_store(&url);
    seed(&client, "broken");
    let export = runtime::sessions_dir(&client.dir).join("broken.json");
    let original_export = std::fs::read(&export).expect("export");
    let tree = runtime::session_tree_path(&client.dir, "broken").expect("tree path");
    std::fs::write(&tree, "bad authoritative tree").expect("corrupt tree");
    for (index, (id, code)) in [
        ("../escape", "invalid_session_id"),
        ("x:y", "invalid_session_id"),
        ("reserved.TrEe", "invalid_session_id"),
        ("", "invalid_session_id"),
        ("missing", "session_not_found"),
        ("broken", "session_restore_failed"),
    ]
    .into_iter()
    .enumerate()
    {
        let messages = send_run(
            &mut client,
            &format!("reject-{index}"),
            Some(id),
            "never sent",
        );
        assert_eq!(messages.len(), 2, "rejection then settled only");
        assert_eq!(messages[0]["error"]["code"], code);
        assert_eq!(messages[1]["event"]["event"], "agent_settled");
    }
    assert_eq!(
        std::fs::read(&export).expect("unchanged export"),
        original_export
    );
    assert_eq!(
        std::fs::read_to_string(&tree).expect("unchanged tree"),
        "bad authoritative tree"
    );
    let sessions = runtime::list_sessions(&client.dir).expect("unchanged initial session");
    assert_eq!(sessions.len(), 1, "invalid IDs never create sessions");
    let messages = send_run(&mut client, "valid", None, "valid prompt");
    assert_lifecycle(&messages, "valid", true);
    routed_result(&messages, &sessions[0].id);
    client.finish(true);
    let request = worker.join().expect("one provider request");
    assert!(!request[0]["messages"].to_string().contains("never sent"));
}

#[test]
fn default_mode_keeps_session_id_as_metadata() {
    let (url, worker) = server(1, |_| {});
    let mut client = Client::new(&url);
    let messages = send_run(
        &mut client,
        "legacy",
        Some("../metadata-only"),
        "legacy prompt",
    );
    assert_lifecycle(&messages, "legacy", true);
    assert!(messages[2]["result"].get("session_id").is_none());
    client.finish(true);
    assert_eq!(worker.join().expect("provider").len(), 1);
}

#[test]
fn failed_save_blocks_switching_and_alias_does_not_reload_stale_disk_state() {
    let (paths_tx, paths_rx) = mpsc::channel::<PathBuf>();
    let (url, worker) = server(4, move |index| {
        if index == 0 {
            let export = paths_rx.recv_timeout(WAIT).expect("export path");
            std::fs::remove_file(&export).expect("remove export");
            std::fs::create_dir(&export).expect("block export");
        }
    });
    let mut client = Client::with_store(&url);
    let a = seed(&client, "a");
    let b = seed(&client, "b");
    let export = runtime::sessions_dir(&client.dir).join("a.json");
    paths_tx.send(export.clone()).expect("block path");
    let messages = send_run(&mut client, "a1", Some("a"), "first unsaved prompt");
    assert_lifecycle(&messages, "a1", false);
    assert_eq!(messages[2]["error"]["code"], "session_save_failed");
    let messages = send_run(&mut client, "blocked", Some("b"), "must not run on b");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["error"]["code"], "session_save_failed");
    assert_eq!(
        runtime::load_session_state(&client.dir, "b")
            .expect("untouched b")
            .1,
        b
    );
    // Deliberately leave an older disk snapshot: the live same-session state,
    // including case/symlink aliases, must win rather than reloading that file.
    let tree_path = runtime::session_tree_path(&client.dir, "a").expect("path");
    std::fs::write(&tree_path, serde_json::to_vec(&a).expect("old snapshot")).expect("stale disk");
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        &tree_path,
        runtime::session_tree_path(&client.dir, "alias").expect("alias path"),
    )
    .expect("managed alias");
    let alias = if cfg!(windows) { "A" } else { "alias" };
    std::fs::remove_dir(&export).expect("fix export");
    let messages = send_run(&mut client, "a2", Some(alias), "second prompt");
    routed_result(&messages, "a");
    routed_result(&send_run(&mut client, "b1", Some("b"), "b prompt"), "b");
    routed_result(&send_run(&mut client, "a3", Some("a"), "third prompt"), "a");
    client.finish(true);
    let requests = worker.join().expect("provider");
    assert!(requests[1]["messages"]
        .to_string()
        .contains("first unsaved prompt"));
    assert!(requests[2]["messages"].to_string().contains("edited-b"));
    assert!(!requests[2]["messages"]
        .to_string()
        .contains("must not run on b"));
    assert!(requests[3]["messages"]
        .to_string()
        .contains("second prompt"));
    retained(
        &a,
        &runtime::load_session_state(&client.dir, "a")
            .expect("canonical a")
            .1,
    );
}

#[test]
fn cancelled_routed_batch_keeps_follow_up_on_the_same_session() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let (started, ready) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut warmup = accept(&listener);
        read_request(&warmup);
        answer(&mut warmup, ANSWER);
        let mut first = accept(&listener);
        read_request(&first);
        started.send(()).expect("started");
        assert_eq!(first.read(&mut [0; 1]).expect("cancelled connection"), 0);
        let mut second = accept(&listener);
        let request = read_request(&second);
        answer(&mut second, ANSWER);
        request
    });
    let mut client = Client::with_store(&url);
    seed(&client, "a");
    let b = seed(&client, "b");
    routed_result(&send_run(&mut client, "warmup", Some("a"), "warmup"), "a");
    #[cfg(unix)]
    let alias_path = runtime::session_tree_path(&client.dir, "alias").expect("alias path");
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        runtime::session_tree_path(&client.dir, "a").expect("a path"),
        &alias_path,
    )
    .expect("alias a");
    let alias = if cfg!(windows) { "A" } else { "alias" };
    client.send(&json!({"type":"run","request_id":"req-batch","run_id":"batch","session_id":alias,"prompt":"root cancelled"}));
    ready.recv_timeout(WAIT).expect("root started");
    let mut messages = Vec::new();
    enqueue_and_wait(&mut client, "follow_up", "follow", &mut messages);
    // Routing is resolved only at the root boundary. Retargeting the source
    // alias must not switch an already accepted queued turn to another tree.
    #[cfg(unix)]
    {
        std::fs::remove_file(&alias_path).expect("remove alias");
        std::os::unix::fs::symlink(
            runtime::session_tree_path(&client.dir, "b").expect("b path"),
            &alias_path,
        )
        .expect("alias b");
    }
    client.send(&json!({"type":"run","request_id":"busy","run_id":"other","session_id":"b","prompt":"never b"}));
    client.send(&cancel("cancel", "batch"));
    messages.extend(client.settled("batch"));
    assert_batch(&messages, &["req-batch", "follow"]);
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "busy" && m["error"]["code"] == "run_active"));
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "req-batch" && m["error"]["code"] == "cancelled"));
    assert!(messages
        .iter()
        .any(|m| m["request_id"] == "follow" && m["result"]["session_id"] == "a"));
    client.finish(true);
    let request = worker.join().expect("provider");
    assert!(request["messages"].to_string().contains("edited-a"));
    assert!(!request["messages"].to_string().contains("edited-b"));
    assert_eq!(
        runtime::load_session_state(&client.dir, "b").expect("b").1,
        b
    );
}
