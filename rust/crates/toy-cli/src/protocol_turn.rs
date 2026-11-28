//! Canonical Runtime execution and persistence; scheduling belongs to jsonl Host.

use super::{
    final_assistant_text, json, jsonl, protocol_event, LiveCli, ProtocolEvent, ProtocolMessage,
    RunContext,
};
use runtime::ProtocolError;
use std::io;

impl LiveCli {
    pub(crate) fn run_protocol_turn(
        &mut self,
        request_id: &str,
        input: &str,
        context: &RunContext,
        emit: &mut dyn FnMut(jsonl::HostUpdate) -> io::Result<()>,
        options: jsonl::HostOptions,
        steering: &mut dyn FnMut() -> Option<String>,
    ) -> io::Result<()> {
        let event_message = |event| ProtocolMessage::Event {
            request_id: request_id.into(),
            run_id: context.run_id().into(),
            version: 1,
            event,
        };
        emit(jsonl::HostUpdate::TurnStarted(self.protocol_checkpoint()))?;
        emit(event_message(ProtocolEvent::AgentStart).into())?;
        let mut output_error = None;
        // Machine hosts never prompt on stdin. No new approval channel.
        let mut sink = |event| {
            if output_error.is_none() {
                if let Some(event) = protocol_event(event, options.stream_events) {
                    if let Err(error) = emit(event_message(event).into()) {
                        output_error = Some(error);
                        context.cancel();
                    }
                }
            }
        };
        let result = if options.inner_steering {
            self.runtime
                .run_turn_in_batch_with_steering(input, None, context, &mut sink, steering)
        } else {
            self.runtime
                .run_turn_in_batch(input, None, context, &mut sink)
        };
        if options.inner_steering && output_error.is_none() {
            if let Err(error) = emit(jsonl::HostUpdate::SteeringRecorded) {
                output_error = Some(error);
                context.cancel();
            }
        }
        // Call even after text/recorded observation fails: it must attempt save.
        let saved = self.persist_protocol_turn(emit);
        if let Some(error) = output_error {
            return Err(error);
        }
        let completion = jsonl::TurnCompletion {
            save_error: saved?,
            result: result.map(|summary| {
                let mut value = json!({"message":final_assistant_text(&summary), "iterations":summary.iterations});
                if options.session_store {
                    value["session_id"] = json!(self.session.id);
                }
                value
            }).map_err(|error| ProtocolError { code: "agent_error".into(), message: error.to_string() }),
        };
        if options.inner_steering {
            emit(jsonl::HostUpdate::TurnFinished(completion))
        } else {
            // Preserve the legacy wire path; only opt-in completion is bundled
            // under the scheduling lock with its incorporated input receipts.
            emit(
                event_message(ProtocolEvent::AgentEnd {
                    ok: completion.error(context).is_none(),
                })
                .into(),
            )?;
            emit(completion.response(request_id.into(), context).into())
        }
    }

    fn persist_protocol_turn(
        &mut self,
        emit: &mut dyn FnMut(jsonl::HostUpdate) -> io::Result<()>,
    ) -> io::Result<Option<String>> {
        let before = emit(jsonl::HostUpdate::SaveStarted(self.protocol_checkpoint())).err();
        let saved = self.persist_session();
        let after = emit(jsonl::HostUpdate::SaveFinished {
            checkpoint: self.protocol_checkpoint(),
            ok: saved.is_ok(),
        })
        .err();
        if let Some(error) = before.or(after) {
            return Err(error);
        }
        Ok(saved.err().map(|error| error.to_string()))
    }
}
