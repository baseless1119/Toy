//! Opt-in input ownership and terminal responses; never a model/tool loop.

#[cfg(test)]
use super::Phase;
use super::{Host, PendingTurn};
use runtime::{ProtocolError, ProtocolEvent, ProtocolMessage, RunContext};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::{Mutex, MutexGuard};

#[derive(Default)]
pub(super) struct Inputs {
    pub queue: runtime::TurnQueue<PendingTurn>,
    pub transferred: VecDeque<String>,
}

pub(super) fn lock_inputs(inputs: &Mutex<Inputs>) -> io::Result<MutexGuard<'_, Inputs>> {
    inputs
        .lock()
        .map_err(|_| io::Error::other("JSONL input lock poisoned"))
}

/// This lock protects only the queue/ownership ledger, never protocol I/O.
pub(super) fn poll_steering(
    inputs: &Mutex<Inputs>,
    context: &RunContext,
) -> io::Result<Option<String>> {
    let mut inputs = lock_inputs(inputs).inspect_err(|_| context.cancel())?;
    if context.is_cancelled() {
        return Ok(None);
    }
    let Some(input) = inputs.queue.drain_steering() else {
        return Ok(None);
    };
    inputs.transferred.push_back(input.request_id);
    Ok(Some(input.prompt))
}

pub(crate) struct TurnCompletion {
    pub result: Result<serde_json::Value, ProtocolError>,
    pub save_error: Option<String>,
}

impl TurnCompletion {
    pub(crate) fn error(&self, context: &RunContext) -> Option<ProtocolError> {
        if let Some(message) = &self.save_error {
            Some(ProtocolError {
                code: "session_save_failed".into(),
                message: message.clone(),
            })
        } else if context.is_cancelled() {
            Some(ProtocolError {
                code: if context.is_timed_out() {
                    "timed_out"
                } else {
                    "cancelled"
                }
                .into(),
                message: "run interrupted".into(),
            })
        } else {
            self.result.as_ref().err().cloned()
        }
    }

    pub(crate) fn response(self, request_id: String, context: &RunContext) -> ProtocolMessage {
        let error = self.error(context);
        ProtocolMessage::Response {
            request_id,
            run_id: context.run_id().into(),
            ok: error.is_none(),
            result: if error.is_none() {
                self.result.ok()
            } else {
                None
            },
            error,
        }
    }
}

impl<W: Write> Host<W> {
    #[cfg(test)]
    pub(super) fn take_steering(&mut self) -> Option<String> {
        if !self.options.inner_steering {
            return None;
        }
        let active = self.active.as_mut()?;
        if active.phase != Phase::Running || active.interrupting || active.context.is_cancelled() {
            return None;
        }
        poll_steering(&active.inputs, &active.context).expect("healthy inputs")
    }

    pub(super) fn record_steering(&mut self) -> io::Result<()> {
        let active = self
            .active
            .as_ref()
            .ok_or_else(|| io::Error::other("record without active turn"))?;
        let owner_request_id = active.request_id.clone();
        let run_id = active.context.run_id().to_owned();
        // Only the execution thread calls this after Runtime returns. The poll
        // callback itself must not perform I/O or claim canonical observation.
        let ids: Vec<_> = lock_inputs(&active.inputs)?
            .transferred
            .iter()
            .cloned()
            .collect();
        for request_id in ids {
            self.emit(&ProtocolMessage::Event {
                request_id,
                run_id: run_id.clone(),
                version: 1,
                event: ProtocolEvent::SteeringRecorded {
                    owner_request_id: owner_request_id.clone(),
                },
            })?;
        }
        Ok(())
    }

    pub(super) fn complete_turn(&mut self, completion: TurnCompletion) -> io::Result<()> {
        let active = self
            .active
            .as_ref()
            .ok_or_else(|| io::Error::other("completion without active turn"))?;
        // Called under the scheduling lock. Freeze once, then emit the entire
        // bounded terminal group without controls changing its outcome.
        let response = completion.response(active.request_id.clone(), &active.context);
        let ProtocolMessage::Response { ok, error, .. } = &response else {
            unreachable!("completion always constructs a response")
        };
        let ok = *ok;
        let error = error.clone();
        let owner_request_id = active.request_id.clone();
        let run_id = active.context.run_id().to_owned();
        let inputs = std::sync::Arc::clone(&active.inputs);
        self.emit(&ProtocolMessage::Event {
            request_id: owner_request_id.clone(),
            run_id: run_id.clone(),
            version: 1,
            event: ProtocolEvent::AgentEnd { ok },
        })?;
        self.emit(&response)?;
        while let Some(request_id) = {
            let guard = lock_inputs(&inputs)?;
            guard.transferred.front().cloned()
        } {
            let result = ok.then(|| {
                let mut receipt = serde_json::json!({"disposition":"incorporated", "owner_request_id":owner_request_id});
                if self.options.session_store {
                    receipt["session_id"] = serde_json::json!(self.checkpoint.session_id);
                }
                receipt
            });
            self.emit(&ProtocolMessage::Response {
                request_id,
                run_id: run_id.clone(),
                ok,
                result,
                error: error.clone(),
            })?;
            lock_inputs(&inputs)?.transferred.pop_front();
        }
        Ok(())
    }
}
