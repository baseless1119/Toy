use super::support::*;
use serde_json::{json, Value};

const BODY: &str = "SKILL_BODY_ONLY_AFTER_EXPLICIT_READ_7e83";
#[derive(Clone, Copy)]
enum Case {
    Trusted,
    Untrusted,
    DisabledRead,
}
fn serve(listener: &std::net::TcpListener, case: Case) {
    let mut first = accept(listener);
    let initial = request(&first);
    let system = initial["system"].to_string();
    assert!(!system.contains(BODY));
    assert!(!initial["messages"].to_string().contains(BODY));
    if matches!(case, Case::Untrusted) {
        assert!(!system.contains("Review metadata only"));
        text(&mut first, "no auto activation");
        return;
    }
    assert!(system.contains("Review metadata only"));
    assert!(system.contains("read_file"));
    answer(
        &mut first,
        &tool(
            "read_file",
            "activate-review",
            &json!({"path":".toy/skills/review.md"}),
        ),
    );
    let mut second = accept(listener);
    let after = request(&second);
    assert!(!after["system"].to_string().contains(BODY));
    let result = blocks(&after)
        .into_iter()
        .find(|block| block["type"] == "tool_result" && block["tool_use_id"] == "activate-review")
        .unwrap();
    if matches!(case, Case::DisabledRead) {
        assert_eq!(result["is_error"], true);
        assert!(!result.to_string().contains(BODY));
    } else {
        assert!(result.to_string().contains(BODY));
    }
    text(&mut second, "done");
}
fn run(case: Case) {
    let (listener, url) = listener();
    let server = std::thread::spawn(move || serve(&listener, case));
    let contents = format!("---\ndescription: Review metadata only\n---\n{BODY}\n");
    let extra = if matches!(case, Case::DisabledRead) {
        vec!["--allowedTools", "bash"]
    } else {
        vec!["jsonl"]
    };
    let mut toy = Toy::with_skills(
        &url,
        &[(".toy/skills/review.md", &contents)],
        !matches!(case, Case::Untrusted),
        &extra,
    );
    if matches!(case, Case::DisabledRead) {
        toy.send("review");
    } else {
        toy.send(&json!({"type":"run","request_id":"skill-request","run_id":"skill-run","prompt":"review"}).to_string());
    }
    toy.eof();
    toy.finish();
    server.join().unwrap();
    if matches!(case, Case::DisabledRead) {
        assert_eq!(
            toy.stdout
                .iter()
                .filter(|line| line.as_str() == "[settled]")
                .count(),
            1
        );
    } else {
        let messages: Vec<Value> = toy
            .stdout
            .iter()
            .map(|line| serde_json::from_str(line).expect("JSONL stdout must remain pure JSON"))
            .collect();
        assert_eq!(
            messages
                .iter()
                .filter(|value| value["event"]["event"] == "agent_settled")
                .count(),
            1
        );
    }
    let session = toy.session();
    assert_eq!(user_texts(&session), ["review"]);
    let results: Vec<_> = session
        .messages
        .iter()
        .flat_map(|message| &message.blocks)
        .filter_map(|block| {
            if let runtime::ContentBlock::ToolResult {
                tool_use_id,
                output,
                is_error,
                ..
            } = block
            {
                Some((tool_use_id, output, is_error))
            } else {
                None
            }
        })
        .collect();
    if matches!(case, Case::Untrusted) {
        assert_eq!(results.len(), 0);
        assert!(!session.to_json().render().contains(BODY));
        assert!(toy.stderr.join("\n").contains("skills:trust_required"));
    } else {
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, "activate-review");
        assert_eq!(*results[0].2, matches!(case, Case::DisabledRead));
        assert_eq!(results[0].1.contains(BODY), matches!(case, Case::Trusted));
        assert!(toy.stderr.join("\n").contains("skills:indexed"));
    }
}
#[test]
fn trusted_jsonl_skill_activates_only_through_real_read_file_result() {
    run(Case::Trusted);
}
#[test]
fn default_jsonl_does_not_load_untrusted_skill_metadata_or_body() {
    run(Case::Untrusted);
}
#[test]
fn skill_index_cannot_bypass_disabled_read_file_tool() {
    run(Case::DisabledRead);
}
