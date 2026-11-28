use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProtocolMessage {
    /// Host state query. Optional `run_id` is correlation only, not a selector.
    GetState {
        request_id: String,
        #[serde(default)]
        run_id: String,
    },
    /// Discover this host's configured wire capabilities without starting a run.
    GetCapabilities {
        request_id: String,
        #[serde(default)]
        run_id: String,
    },
    Run {
        request_id: String,
        session_id: Option<String>,
        run_id: String,
        prompt: String,
    },
    Cancel {
        request_id: String,
        run_id: String,
    },
    Steering {
        request_id: String,
        run_id: String,
        prompt: String,
    },
    FollowUp {
        request_id: String,
        run_id: String,
        prompt: String,
    },
    Interrupt {
        request_id: String,
        run_id: String,
    },
    Event {
        request_id: String,
        run_id: String,
        version: u32,
        event: ProtocolEvent,
    },
    Response {
        request_id: String,
        run_id: String,
        ok: bool,
        result: Option<serde_json::Value>,
        error: Option<ProtocolError>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProtocolError {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ProtocolEvent {
    TextDelta {
        delta: String,
    },
    TurnStart,
    TurnEnd,
    AgentStart,
    AgentEnd {
        ok: bool,
    },
    AgentSettled,
    TurnQueued {
        kind: String,
    },
    /// Opt-in host receipt: canonical input recorded, not a save acknowledgement.
    SteeringRecorded {
        owner_request_id: String,
    },
    ToolStart {
        tool_name: String,
        call_id: String,
    },
    ToolEnd {
        call_id: String,
        ok: bool,
        cancelled: bool,
        timed_out: bool,
        duration_ms: u64,
    },
}

impl ProtocolMessage {
    pub fn encode(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    pub fn decode(line: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(line)
    }
}

#[cfg(test)]
mod tests {
    use super::ProtocolMessage;

    #[test]
    fn round_trips_run_request_as_one_jsonl_line() {
        let message = ProtocolMessage::Run {
            request_id: "req-1".into(),
            session_id: Some("session-1".into()),
            run_id: "run-1".into(),
            prompt: "hello".into(),
        };
        let line = message.encode().expect("encode");
        assert!(!line.contains('\n'));
        assert_eq!(ProtocolMessage::decode(&line).expect("decode"), message);
    }

    #[test]
    fn round_trips_versioned_lifecycle_event() {
        let message = ProtocolMessage::Event {
            request_id: "req-1".into(),
            run_id: "run-1".into(),
            version: 1,
            event: super::ProtocolEvent::AgentSettled,
        };
        assert_eq!(
            ProtocolMessage::decode(&message.encode().expect("encode")).expect("decode"),
            message
        );
    }

    #[test]
    fn round_trips_queue_control_messages() {
        for line in [
            r#"{"type":"steering","request_id":"s","run_id":"r","prompt":"now"}"#,
            r#"{"type":"follow_up","request_id":"f","run_id":"r","prompt":"later"}"#,
            r#"{"type":"interrupt","request_id":"i","run_id":"r"}"#,
            r#"{"type":"event","request_id":"s","run_id":"r","version":1,"event":{"event":"turn_queued","kind":"steering"}}"#,
        ] {
            let message = ProtocolMessage::decode(line).expect("decode");
            assert_eq!(
                ProtocolMessage::decode(&message.encode().expect("encode")).expect("round trip"),
                message
            );
        }
    }

    #[test]
    fn round_trips_optional_stream_progress_without_splitting_jsonl_records() {
        for event in [
            super::ProtocolEvent::TurnStart,
            super::ProtocolEvent::TextDelta {
                delta: "hello\n世界\u{2028}\u{2029}".into(),
            },
            super::ProtocolEvent::TurnEnd,
        ] {
            let message = ProtocolMessage::Event {
                request_id: "req".into(),
                run_id: "run".into(),
                version: 1,
                event,
            };
            let line = message.encode().expect("encode");
            assert!(!line.contains('\n'));
            assert_eq!(ProtocolMessage::decode(&line).expect("decode"), message);
        }
    }

    #[test]
    fn read_only_queries_allow_omitted_or_explicit_correlation_ids() {
        for kind in ["get_state", "get_capabilities"] {
            for run_id in [None, Some("inspection-only")] {
                let mut value = serde_json::json!({"type":kind, "request_id":"query"});
                if let Some(id) = run_id {
                    value["run_id"] = id.into();
                }
                let message = ProtocolMessage::decode(&value.to_string()).expect("query");
                match &message {
                    ProtocolMessage::GetState {
                        request_id,
                        run_id: id,
                    }
                    | ProtocolMessage::GetCapabilities {
                        request_id,
                        run_id: id,
                    } => {
                        assert_eq!(request_id, "query");
                        assert_eq!(id, run_id.unwrap_or_default());
                    }
                    _ => panic!("expected read-only query"),
                }
                assert_eq!(
                    ProtocolMessage::decode(&message.encode().expect("encode")).expect("decode"),
                    message
                );
            }
            assert!(
                ProtocolMessage::decode(&serde_json::json!({"type":kind}).to_string()).is_err()
            );
        }
    }

    #[test]
    fn represents_structured_errors() {
        let message = ProtocolMessage::Response {
            request_id: "req-1".into(),
            run_id: "run-1".into(),
            ok: false,
            result: None,
            error: Some(super::ProtocolError {
                code: "cancelled".into(),
                message: "stopped".into(),
            }),
        };
        let decoded = ProtocolMessage::decode(&message.encode().expect("encode")).expect("decode");
        assert_eq!(decoded, message);
    }
}
