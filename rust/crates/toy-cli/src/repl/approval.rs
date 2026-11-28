use super::{deny, Controller, PendingApproval};
use runtime::{PermissionPromptDecision, PermissionPrompter, PermissionRequest, RunContext};
use std::io::{self, Write};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

impl Controller {
    pub(in crate::repl) fn register_approval(
        &self,
    ) -> Result<(u64, Receiver<PermissionPromptDecision>), String> {
        let mut state = self.lock()?;
        if state.input_closed
            || state
                .active
                .as_ref()
                .is_none_or(|active| active.token().load(Ordering::Acquire))
        {
            return Err("Approval unavailable: input closed or work cancelled".into());
        }
        if state.approval.is_some() {
            return Err("An approval is already pending".into());
        }
        let id = state.next_approval;
        state.next_approval = id.checked_add(1).ok_or("Approval ID exhausted")?;
        let (reply, rx) = mpsc::channel();
        state.approval = Some(PendingApproval { id, reply });
        Ok((id, rx))
    }
    pub fn answer_approval(&self, id: u64, allow: bool) -> Result<(), String> {
        let (pending, cancelled) = {
            let mut state = self.lock()?;
            if state
                .approval
                .as_ref()
                .is_none_or(|pending| pending.id != id)
            {
                return Err("No matching pending approval; stale replies are rejected".into());
            }
            let cancelled = state.input_closed
                || state
                    .active
                    .as_ref()
                    .is_none_or(|active| active.token().load(Ordering::Acquire));
            (state.approval.take().expect("matched approval"), cancelled)
        };
        if cancelled {
            deny(Some(pending), "Approval expired");
            return Err("Approval expired".into());
        }
        pending
            .reply
            .send(if allow {
                PermissionPromptDecision::Allow
            } else {
                PermissionPromptDecision::Deny {
                    reason: "Explicit user denial".into(),
                }
            })
            .map_err(|_| "Approval no longer waiting".into())
    }
    fn withdraw_approval(&self, id: u64) {
        let pending = self.lock().ok().and_then(|mut state| {
            if state
                .approval
                .as_ref()
                .is_some_and(|pending| pending.id == id)
            {
                state.approval.take()
            } else {
                None
            }
        });
        deny(pending, "Approval withdrawn");
    }
}
pub(in crate::repl) struct ReplPrompter {
    control: Controller,
    context: RunContext,
}
impl ReplPrompter {
    pub fn new(control: Controller, context: RunContext) -> Self {
        Self { control, context }
    }
    fn wait(&self, rx: &Receiver<PermissionPromptDecision>) -> PermissionPromptDecision {
        loop {
            if self.context.is_cancelled() {
                return denial("Approval cancelled/timed out");
            }
            match rx.recv_timeout(Duration::from_millis(25)) {
                Ok(decision) => {
                    return if self.context.is_cancelled() {
                        denial("Approval cancelled/timed out")
                    } else {
                        decision
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return denial("Approval channel disconnected")
                }
            }
        }
    }
}
impl PermissionPrompter for ReplPrompter {
    fn decide(&mut self, request: &PermissionRequest) -> PermissionPromptDecision {
        if self.context.is_cancelled() {
            return denial("Approval cancelled/timed out");
        }
        let (id, rx) = match self.control.register_approval() {
            Ok(value) => value,
            Err(error) => return denial(&error),
        };
        let printed = writeln!(io::stderr(), "\n[approval {id}] tool={} required={} input={}\nReply /approve {id} or /deny {id}; plain y/yes is NOT approval.", request.tool_name, request.required_mode.as_str(), request.input);
        let decision = if printed.is_err() {
            denial("Approval output failed")
        } else {
            self.wait(&rx)
        };
        self.control.withdraw_approval(id);
        decision
    }
}
#[cfg(test)]
#[path = "approval_tests.rs"]
mod tests;

fn denial(reason: &str) -> PermissionPromptDecision {
    PermissionPromptDecision::Deny {
        reason: reason.into(),
    }
}
