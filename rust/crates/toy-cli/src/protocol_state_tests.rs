use super::*;

fn fixture_cli(root: &Path, url: String) -> LiveCli {
    let client = AnthropicRuntimeClient {
        mcp: None,
        runtime: tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime"),
        client: AnthropicClient::new("fixture-token").with_base_url(url),
        model: "fixture".into(),
        enable_tools: false,
        emit_output: false,
        allowed_tools: None,
    };
    LiveCli {
        model: "fixture".into(),
        allowed_tools: None,
        permission_mode: PermissionMode::ReadOnly,
        system_prompt: vec![],
        runtime: ConversationRuntime::new(
            Session::new(),
            client,
            CliToolExecutor::new(None, false),
            permission_policy(PermissionMode::ReadOnly),
            vec![],
        ),
        session: SessionHandle {
            id: "canonical".into(),
            path: root.join("canonical.json"),
        },
        repl: None,
    }
}

#[test]
fn inner_steering_observation_and_completion_errors_still_attempt_canonical_save() {
    for failure in ["recorded", "before", "after", "finished"] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("loopback");
        listener.set_nonblocking(true).expect("nonblocking");
        let root = std::env::temp_dir().join(format!(
            "toy-inner-save-{}-{}-{failure}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("fixture root");
        let mut cli = fixture_cli(
            &root,
            format!("http://{}", listener.local_addr().expect("address")),
        );
        let context = RunContext::new("chosen", "batch", root.clone());
        context.cancel(); // No network; cancellation still records the root input.
        let mut stages = Vec::new();
        let error = cli
            .run_protocol_turn(
                "owner",
                "canonical input",
                &context,
                &mut |update| {
                    let stage = match update {
                        jsonl::HostUpdate::TurnStarted(_) => "start",
                        jsonl::HostUpdate::Message(_) => "wire",
                        jsonl::HostUpdate::SteeringRecorded => "recorded",
                        jsonl::HostUpdate::SaveStarted(_) => "before",
                        jsonl::HostUpdate::SaveFinished { ok, .. } => {
                            assert!(ok);
                            "after"
                        }
                        jsonl::HostUpdate::TurnFinished(_) => "finished",
                    };
                    stages.push(stage);
                    if stage == failure {
                        Err(io::Error::other("injected observation/output failure"))
                    } else {
                        Ok(())
                    }
                },
                jsonl::HostOptions {
                    inner_steering: true,
                    ..Default::default()
                },
                &mut || panic!("pre-cancelled Runtime must not poll steering"),
            )
            .expect_err("fault must remain visible");
        assert_eq!(error.to_string(), "injected observation/output failure");
        assert!(stages.contains(&"before") && stages.contains(&"after"));
        let (saved, tree) = runtime::load_session_state_from_path(&cli.session.path)
            .expect("canonical save attempted despite output error");
        assert_eq!(saved.messages.len(), 1);
        assert_eq!(
            tree.restore_session().expect("projection").messages,
            saved.messages
        );
        assert_eq!(
            listener.accept().expect_err("no provider request").kind(),
            io::ErrorKind::WouldBlock
        );
        fs::remove_dir_all(root).expect("remove fixture");
    }
}

#[test]
fn checkpoint_publication_errors_never_skip_canonical_save() {
    for fail_before in [true, false] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("loopback");
        listener.set_nonblocking(true).expect("nonblocking");
        let root = env::temp_dir().join(format!(
            "toy-checkpoint-save-{}-{fail_before}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        fs::create_dir_all(&root).expect("workspace");
        let mut cli = fixture_cli(
            &root,
            format!("http://{}", listener.local_addr().expect("address")),
        );
        let context = RunContext::new("metadata-is-not-canonical", "batch", root.clone());
        context.cancel();
        let mut stages = Vec::new();
        let mut snapshots = Vec::new();
        let error = cli
            .run_protocol_turn(
                "request",
                "question",
                &context,
                &mut |update| {
                    let stage = match &update {
                        jsonl::HostUpdate::Message(_) => "wire",
                        jsonl::HostUpdate::SteeringRecorded
                        | jsonl::HostUpdate::TurnFinished(_) => "unexpected",
                        jsonl::HostUpdate::TurnStarted(checkpoint) => {
                            snapshots.push(checkpoint.clone());
                            "start"
                        }
                        jsonl::HostUpdate::SaveStarted(checkpoint) => {
                            snapshots.push(checkpoint.clone());
                            "before"
                        }
                        jsonl::HostUpdate::SaveFinished { checkpoint, ok } => {
                            assert!(*ok, "save happened even if previous publication failed");
                            snapshots.push(checkpoint.clone());
                            "after"
                        }
                    };
                    stages.push(stage);
                    if stage == if fail_before { "before" } else { "after" } {
                        Err(io::Error::other("injected checkpoint publication failure"))
                    } else {
                        Ok(())
                    }
                },
                jsonl::HostOptions::default(),
                &mut || None,
            )
            .expect_err("observation failure is reported");
        assert_eq!(error.to_string(), "injected checkpoint publication failure");
        assert_eq!(stages, ["start", "wire", "before", "after"]);
        assert!(snapshots
            .iter()
            .all(|snapshot| snapshot.session_id == "canonical"));
        let (_, tree) = runtime::load_session_state_from_path(&cli.session.path)
            .expect("canonical save was not bypassed");
        assert_eq!(tree, *cli.runtime.session_tree());
        assert_eq!(
            snapshots.last().expect("after save"),
            &cli.protocol_checkpoint()
        );
        assert_eq!(
            listener
                .accept()
                .expect_err("cancelled turn never contacts provider")
                .kind(),
            io::ErrorKind::WouldBlock
        );
        fs::remove_dir_all(root).expect("cleanup");
    }
}
