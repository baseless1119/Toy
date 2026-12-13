use super::*;
use crate::test_support::Project;
use runtime::{ContentBlock, Session};
use serde_json::{json, Value};
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(10);
fn listener() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    (listener, url)
}
fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + WAIT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(WAIT)).unwrap();
                stream.set_write_timeout(Some(WAIT)).unwrap();
                return stream;
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("accept: {error}"),
        }
    }
}
fn read_request(stream: &TcpStream) -> Value {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}
fn text(text: &str) -> String {
    format!(
        "data: {}\n\ndata: {{\"type\":\"message_stop\"}}\n\n",
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":text}})
    )
}
fn answer(stream: &mut TcpStream, body: &str) {
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    stream.flush().unwrap();
}
fn prefix(stream: &mut TcpStream) {
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {}\n\n", json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"live first"}})).unwrap();
    stream.flush().unwrap();
}
fn request(project: &Project, url: String) -> TurnRequest {
    TurnRequest {
        project_root: project.0.clone(),
        session_id: "loopback".into(),
        tree: SessionTree::from_linear_session(&Session::new()),
        settings: Settings {
            token: "fixture-not-a-real-credential".into(),
            base_url: url,
            protocol: api::ApiProtocol::Anthropic,
            model: "fixture-model".into(),
            inject_file: String::new(),
            ..Settings::default()
        },
        permission_mode: PermissionMode::ReadOnly,
        user_input: "root".into(),
    }
}
fn until(
    rx: &mpsc::Receiver<UiEvent>,
    events: &mut Vec<UiEvent>,
    predicate: impl Fn(&UiEvent) -> bool,
) {
    loop {
        let event = rx
            .recv_timeout(WAIT)
            .expect("GUI worker event before deadline");
        let done = predicate(&event);
        events.push(event);
        if done {
            break;
        }
    }
}
fn user_texts(request: &Value) -> Vec<String> {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "user")
        .flat_map(|message| message["content"].as_array().unwrap())
        .filter_map(|block| block["text"].as_str().map(str::to_owned))
        .collect()
}
fn assert_final(events: &[UiEvent], project: &Project) {
    let UiEvent::SessionFinished {
        tree: Some(tree),
        save_error: None,
        ..
    } = events.last().unwrap()
    else {
        panic!("missing saved final state")
    };
    assert_eq!(
        runtime::load_session_state(&project.0, "loopback")
            .unwrap()
            .1,
        *tree
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, UiEvent::Agent(runtime::AgentEvent::AgentSettled)))
            .count(),
        1
    );
    assert!(matches!(
        events[events.len() - 2],
        UiEvent::Agent(runtime::AgentEvent::AgentSettled)
    ));
}

fn answer_skill_provider(listener: &TcpListener, trusted: bool, body: &str) {
    let mut first = accept(listener);
    let initial = read_request(&first);
    assert!(!initial.to_string().contains(body));
    assert_eq!(
        initial["system"].to_string().contains("GUI metadata only"),
        trusted
    );
    if trusted {
        let tool = format!("data: {}\n\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\ndata: {{\"type\":\"message_stop\"}}\n\n", json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"gui-skill-read","name":"read_file","input":{"path":".toy/skills/review.md"}}}));
        answer(&mut first, &tool);
        let mut second = accept(listener);
        let after = read_request(&second);
        assert!(!after["system"].to_string().contains(body));
        let result = after["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["content"].as_array().unwrap())
            .find(|b| b["type"] == "tool_result" && b["tool_use_id"] == "gui-skill-read")
            .unwrap();
        assert!(result.to_string().contains(body));
        answer(&mut second, &text("done"));
    } else {
        answer(&mut first, &text("no automatic activation"));
    }
}

fn skill_index_case(trusted: bool) {
    const BODY: &str = "GUI_SKILL_BODY_AFTER_READ_d8a3";
    let project = Project::new();
    std::fs::create_dir_all(project.0.join(".toy/skills")).unwrap();
    std::fs::write(
        project.0.join(".toy/skills/review.md"),
        format!("---\ndescription: GUI metadata only\n---\n{BODY}\n"),
    )
    .unwrap();
    let loader = runtime::ResourceLoader::new(&project.0);
    let skills = loader.skill_index(if trusted {
        std::slice::from_ref(&project.0)
    } else {
        &[]
    });
    let (listener, url) = listener();
    let server = std::thread::spawn(move || answer_skill_provider(&listener, trusted, BODY));
    let req = request(&project, url);
    let control = TurnControl::new(Arc::new(AtomicBool::new(false)));
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut conversation =
            prepare_conversation_with_skills(&req, &tx, &control.token().unwrap(), skills).unwrap();
        let mut prompter = GuiPermissionPrompter {
            tx: super::EventSink::new(tx.clone(), None),
            granted_tools: HashSet::new(),
            control: control.clone(),
        };
        run_batch(&mut conversation, &req, &tx, &control, &mut prompter);
    });
    let mut events = Vec::new();
    until(&rx, &mut events, |event| {
        matches!(event, UiEvent::SessionFinished { .. })
    });
    worker.join().unwrap();
    server.join().unwrap();
    assert_final(&events, &project);
    let diagnostics = events
        .iter()
        .find_map(|event| {
            if let UiEvent::SkillDiagnostics(items) = event {
                Some(items)
            } else {
                None
            }
        })
        .unwrap();
    let expected = if trusted {
        runtime::ResourceDiagnosticCode::Indexed
    } else {
        runtime::ResourceDiagnosticCode::TrustRequired
    };
    assert!(diagnostics.iter().any(|item| item.code == expected));
    assert!(!format!("{diagnostics:?}").contains(BODY));
    let (session, _) = runtime::load_session_state(&project.0, "loopback").unwrap();
    let results: Vec<_> = session
        .messages
        .iter()
        .flat_map(|m| &m.blocks)
        .filter_map(|block| {
            if let ContentBlock::ToolResult {
                tool_use_id,
                output,
                ..
            } = block
            {
                Some((tool_use_id, output))
            } else {
                None
            }
        })
        .collect();
    if trusted {
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, "gui-skill-read");
        assert!(results[0].1.contains(BODY));
    } else {
        assert_eq!(results.len(), 0);
        assert!(!session.to_json().render().contains(BODY));
    }
}
#[test]
fn trusted_gui_skill_is_metadata_only_until_real_read_file_tool_result() {
    skill_index_case(true);
}
#[test]
fn untrusted_gui_skill_reports_denial_without_injecting_metadata_or_body() {
    skill_index_case(false);
}

#[test]
fn live_worker_accepts_steering_and_follow_up_without_rebuilding_runtime() {
    let project = Project::new();
    let (listener, url) = listener();
    let (release, gate) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let mut first = accept(&listener);
        assert_eq!(user_texts(&read_request(&first)), ["root"]);
        prefix(&mut first);
        gate.recv_timeout(WAIT).unwrap();
        write!(first, "data: {{\"type\":\"message_stop\"}}\n\n").unwrap();
        first.flush().unwrap();
        drop(first);
        let mut second = accept(&listener);
        assert_eq!(user_texts(&read_request(&second)), ["root", "steer"]);
        answer(&mut second, &text("owner answer"));
        let mut third = accept(&listener);
        assert_eq!(
            user_texts(&read_request(&third)),
            ["root", "steer", "follow"]
        );
        answer(&mut third, &text("follow answer"));
    });
    let control = TurnControl::new(Arc::new(AtomicBool::new(false)));
    let (tx, rx) = mpsc::channel();
    spawn_turn(request(&project, url), tx, control.clone());
    let mut events = Vec::new();
    until(
        &rx,
        &mut events,
        |event| matches!(event, UiEvent::Agent(runtime::AgentEvent::TextDelta(text)) if text == "live first"),
    );
    let steer = control
        .enqueue("steer".into(), InputKind::Steering)
        .unwrap();
    let follow = control
        .enqueue("follow".into(), InputKind::FollowUp)
        .unwrap();
    release.send(()).unwrap();
    until(&rx, &mut events, |event| {
        matches!(event, UiEvent::SessionFinished { .. })
    });
    server.join().unwrap();
    assert_final(&events, &project);
    assert!(events
        .iter()
        .any(|event| matches!(event, UiEvent::InputRecorded { id, owner: 0 } if *id == steer)));
    assert!(events.iter().any(|event| matches!(event, UiEvent::OwnerFinished { id, incorporated, error: None, save_error: None, .. } if *id == follow && incorporated.is_empty())));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, UiEvent::Agent(runtime::AgentEvent::AgentStart)))
            .count(),
        2
    );
}

fn tool_pair() -> String {
    let mut body = String::new();
    for (index, id, path) in [(0, "gui-one", "one.txt"), (1, "gui-two", "two.txt")] {
        let start = json!({"type":"content_block_start","index":index,"content_block":{"type":"tool_use","id":id,"name":"read_file","input":{"path":path}}});
        writeln!(
            body,
            "data: {start}\n\ndata: {}\n",
            json!({"type":"content_block_stop","index":index})
        )
        .unwrap();
    }
    body.push_str("data: {\"type\":\"message_stop\"}\n\n");
    body
}

#[test]
fn cancelled_root_does_not_poison_follow_up_provider_tools_or_steering_owner() {
    let project = Project::new();
    std::fs::write(project.0.join("one.txt"), "one payload").unwrap();
    std::fs::write(project.0.join("two.txt"), "two payload").unwrap();
    let (listener, url) = listener();
    let (release, gate) = mpsc::channel();
    let (tool_release, tool_gate) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let mut first = accept(&listener);
        read_request(&first);
        prefix(&mut first);
        gate.recv_timeout(WAIT).unwrap();
        assert_eq!(first.read(&mut [0; 1]).expect("cancelled first stream"), 0);
        drop(first);
        let mut second = accept(&listener);
        assert_eq!(user_texts(&read_request(&second)), ["root", "follow"]);
        tool_gate.recv_timeout(WAIT).unwrap();
        answer(&mut second, &tool_pair());
        let mut third = accept(&listener);
        let request = read_request(&third);
        answer(&mut third, &text("after actual tools"));
        request
    });
    let control = TurnControl::new(Arc::new(AtomicBool::new(false)));
    let (tx, rx) = mpsc::channel();
    spawn_turn(request(&project, url), tx, control.clone());
    let mut events = Vec::new();
    until(
        &rx,
        &mut events,
        |event| matches!(event, UiEvent::Agent(runtime::AgentEvent::TextDelta(text)) if text == "live first"),
    );
    let follow = control
        .enqueue("follow".into(), InputKind::FollowUp)
        .unwrap();
    control.cancel().unwrap();
    release.send(()).unwrap();
    until(
        &rx,
        &mut events,
        |event| matches!(event, UiEvent::OwnerStarted { id, .. } if *id == follow),
    );
    let steer = control
        .enqueue("after tools".into(), InputKind::Steering)
        .unwrap();
    tool_release.send(()).unwrap();
    until(&rx, &mut events, |event| {
        matches!(event, UiEvent::SessionFinished { .. })
    });
    let request = server.join().unwrap();
    assert_final(&events, &project);
    let blocks: Vec<_> = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().unwrap())
        .collect();
    let results: Vec<_> = blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| block["type"] == "tool_result")
        .collect();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].1["tool_use_id"], "gui-one");
    assert_eq!(results[1].1["tool_use_id"], "gui-two");
    assert!(results[0].1.to_string().contains("one payload"));
    assert!(results[1].1.to_string().contains("two payload"));
    let position = blocks
        .iter()
        .position(|block| block["text"] == "after tools")
        .unwrap();
    assert!(results.iter().all(|(index, _)| *index < position));
    assert!(events.iter().any(|event| matches!(event, UiEvent::InputRecorded { id, owner } if *id == steer && *owner == follow)));
    assert!(events.iter().any(|event| matches!(
        event,
        UiEvent::OwnerFinished {
            id: 0,
            error: Some(_),
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(event, UiEvent::OwnerFinished { id, incorporated, error: None, save_error: None, .. } if *id == follow && incorporated == &[steer])));
    let canonical = runtime::load_session_state(&project.0, "loopback")
        .unwrap()
        .0;
    assert!(
        !canonical
            .messages
            .iter()
            .flat_map(|message| &message.blocks)
            .any(|block| matches!(block, ContentBlock::Text { text } if text == "live first")),
        "cancelled preview must not become canonical"
    );
}
