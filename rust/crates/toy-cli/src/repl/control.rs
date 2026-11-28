use runtime::{PermissionPromptDecision, TurnQueue};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc::Sender, Arc, Mutex, MutexGuard};

#[path = "approval.rs"]
mod approval;
pub(super) use approval::ReplPrompter;

pub(super) const CAPACITY: usize = 64;
pub(super) type InputId = u64;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InputKind {
    Steering,
    FollowUp,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Input {
    pub id: InputId,
    pub text: String,
}
pub(super) enum Accepted {
    Root(Input),
    Queued { id: InputId, kind: InputKind },
}
struct Batch {
    owner: InputId,
    token: Arc<AtomicBool>,
    queue: TurnQueue<Input>,
    transferred: Vec<InputId>,
    discarded: Vec<InputId>,
    accepting: bool,
}
enum Active {
    Batch(Batch),
    Command(Arc<AtomicBool>),
}
impl Active {
    fn token(&self) -> &Arc<AtomicBool> {
        match self {
            Self::Batch(batch) => &batch.token,
            Self::Command(token) => token,
        }
    }
}
struct PendingApproval {
    id: u64,
    reply: Sender<PermissionPromptDecision>,
}
struct State {
    active: Option<Active>,
    input_closed: bool,
    next_input: u64,
    next_approval: u64,
    approval: Option<PendingApproval>,
}
#[derive(Clone)]
pub(crate) struct Controller(Arc<Mutex<State>>);
impl Controller {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(State {
            active: None,
            input_closed: false,
            next_input: 1,
            next_approval: 1,
            approval: None,
        })))
    }
    fn lock(&self) -> Result<MutexGuard<'_, State>, String> {
        self.0.lock().map_err(|error| {
            if let Some(active) = &error.get_ref().active {
                active.token().store(true, Ordering::Release);
            }
            "REPL input lock poisoned".into()
        })
    }
    pub(super) fn accept(
        &self,
        text: String,
        explicit: Option<InputKind>,
    ) -> Result<Accepted, String> {
        let mut state = self.lock()?;
        if state.input_closed {
            return Err("REPL input closed".into());
        }
        if state.approval.is_some() && explicit.is_none() {
            return Err("Approval pending: use /approve <id> or /deny <id>; queue text explicitly with /steer or /follow-up".into());
        }
        match &state.active {
            Some(Active::Command(_)) => {
                return Err("A slash command is running; text was not accepted".into())
            }
            Some(Active::Batch(batch)) if !batch.accepting => {
                return Err("Batch is stopping/finishing; text was not accepted".into())
            }
            Some(Active::Batch(batch))
                if batch.queue.len() + batch.transferred.len() >= CAPACITY =>
            {
                return Err(
                    "REPL queue full (64 queued + transferred); text was not accepted".into(),
                )
            }
            _ => {}
        }
        let id = state.next_input;
        state.next_input = id.checked_add(1).ok_or("REPL input ID exhausted")?;
        let input = Input { id, text };
        if let Some(Active::Batch(batch)) = &mut state.active {
            let kind = explicit.unwrap_or(InputKind::FollowUp);
            match kind {
                InputKind::Steering => batch.queue.enqueue_steering(input),
                InputKind::FollowUp => batch.queue.enqueue_follow_up(input),
            }
            Ok(Accepted::Queued { id, kind })
        } else {
            state.active = Some(Active::Batch(Batch {
                owner: id,
                token: Arc::new(AtomicBool::new(false)),
                queue: TurnQueue::default(),
                transferred: Vec::new(),
                discarded: Vec::new(),
                accepting: true,
            }));
            Ok(Accepted::Root(input))
        }
    }
    pub fn begin_command(&self) -> Result<(), String> {
        let mut state = self.lock()?;
        if state.input_closed || state.active.is_some() {
            return Err("Slash commands require idle; use /cancel, /stop, /queue or explicit input commands while busy".into());
        }
        state.active = Some(Active::Command(Arc::new(AtomicBool::new(false))));
        Ok(())
    }
    pub fn token(&self) -> Result<Arc<AtomicBool>, String> {
        self.lock()?
            .active
            .as_ref()
            .map(|active| active.token().clone())
            .ok_or_else(|| "No active REPL work".into())
    }
    pub fn is_busy(&self) -> Result<bool, String> {
        Ok(self.lock()?.active.is_some())
    }
    pub(super) fn poll(&self) -> Result<Option<Input>, String> {
        let mut state = self.lock()?;
        let Some(Active::Batch(batch)) = &mut state.active else {
            return Err("No active REPL batch".into());
        };
        if batch.token.load(Ordering::Acquire) {
            return Ok(None);
        }
        let input = batch.queue.drain_steering();
        if let Some(input) = &input {
            batch.transferred.push(input.id);
        }
        Ok(input)
    }
    pub fn freeze(
        &self,
        runtime_error: Option<String>,
        save_error: Option<&str>,
    ) -> Result<Option<String>, String> {
        let state = self.lock()?;
        let Some(Active::Batch(batch)) = &state.active else {
            return Err("No active REPL batch".into());
        };
        Ok(save_error
            .map(str::to_owned)
            .or_else(|| {
                batch
                    .token
                    .load(Ordering::Acquire)
                    .then(|| "Run cancelled".into())
            })
            .or(runtime_error))
    }
    pub(super) fn advance(&self) -> Result<Option<Input>, String> {
        let mut state = self.lock()?;
        let Some(Active::Batch(batch)) = &mut state.active else {
            return Err("No active REPL batch".into());
        };
        batch.transferred.clear();
        let next = batch
            .queue
            .drain_next()
            .map(runtime::QueuedTurn::into_input);
        if let Some(input) = &next {
            batch.owner = input.id;
            batch.token = Arc::new(AtomicBool::new(false));
        } else {
            batch.accepting = false;
        }
        Ok(next)
    }
    pub fn cancel(&self) -> Result<(), String> {
        let pending = {
            let mut state = self.lock()?;
            if let Some(active) = &state.active {
                active.token().store(true, Ordering::Release);
            }
            state.approval.take()
        };
        deny(pending, "Current work cancelled");
        Ok(())
    }
    pub fn stop(&self) -> Result<Vec<InputId>, String> {
        self.close(false, false)
    }
    pub fn close_input(&self, drain: bool) -> Result<Vec<InputId>, String> {
        self.close(true, drain)
    }
    fn close(&self, input_closed: bool, drain: bool) -> Result<Vec<InputId>, String> {
        let (discarded, pending) = {
            let mut state = self.lock()?;
            state.input_closed |= input_closed;
            if !drain {
                if let Some(active) = &state.active {
                    active.token().store(true, Ordering::Release);
                }
            }
            let discarded = if let Some(Active::Batch(batch)) = &mut state.active {
                batch.accepting = false;
                if drain {
                    Vec::new()
                } else {
                    batch.queue.interrupt();
                    let ids: Vec<_> = batch
                        .queue
                        .discard_pending()
                        .into_iter()
                        .map(|input| input.into_input().id)
                        .collect();
                    batch.discarded.extend_from_slice(&ids);
                    ids
                }
            } else {
                Vec::new()
            };
            (discarded, state.approval.take())
        };
        deny(pending, "Input stopped/closed");
        Ok(discarded)
    }
    pub(super) fn take_discarded(&self) -> Result<Vec<InputId>, String> {
        let mut state = self.lock()?;
        Ok(if let Some(Active::Batch(batch)) = &mut state.active {
            std::mem::take(&mut batch.discarded)
        } else {
            Vec::new()
        })
    }
    pub fn finish_work(&self) -> Result<(), String> {
        let pending = {
            let mut state = self.lock()?;
            state.active = None;
            state.approval.take()
        };
        deny(pending, "Work finished");
        Ok(())
    }
    pub fn queue_status(&self) -> Result<String, String> {
        let state = self.lock()?;
        Ok(match &state.active {
            Some(Active::Batch(batch)) => format!(
                "owner={} pending={} transferred={:?} accepting={}",
                batch.owner,
                batch.queue.len(),
                batch.transferred,
                batch.accepting && !state.input_closed
            ),
            Some(Active::Command(_)) => "slash command running".into(),
            None => "idle".into(),
        })
    }
}
fn deny(pending: Option<PendingApproval>, reason: &str) {
    if let Some(pending) = pending {
        let _ = pending.reply.send(PermissionPromptDecision::Deny {
            reason: reason.into(),
        });
    }
}

#[cfg(test)]
#[path = "control_tests.rs"]
mod tests;
