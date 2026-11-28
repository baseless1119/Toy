//! Single-runtime JSONL host. Controls stay responsive while a turn runs.
//! Scheduling uses the runtime queue; settlement means the entire batch is idle.

mod steering;
#[cfg(test)]
mod steering_tests;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
pub(crate) use steering::TurnCompletion;
use steering::{lock_inputs, poll_steering, Inputs};

use runtime::{ProtocolEvent, ProtocolMessage, RunContext};

use crate::protocol_error_response;

const MAX_PENDING_TURNS: usize = 64;

struct PendingTurn {
    request_id: String,
    prompt: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Preparing,
    Running,
    Saving,
    Finishing,
}
impl Phase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Running => "running",
            Self::Saving => "saving",
            Self::Finishing => "finishing",
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct HostOptions {
    pub session_store: bool,
    pub stream_events: bool,
    pub inner_steering: bool,
}

/// Collected only by the execution thread: the selected host handle supplies identity;
/// canonical Runtime getters supply history metadata, never payloads or provider configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionCheckpoint {
    pub session_id: String,
    pub active_entry_id: Option<String>,
    pub message_count: usize,
    pub archived_message_count: usize,
}

/// Internal observations, never accepted from stdin or serialized as wire events.
/// Publishing these must not skip persistence if an observer fails.
pub(crate) enum HostUpdate {
    Message(ProtocolMessage),
    SteeringRecorded,
    TurnFinished(TurnCompletion),
    TurnStarted(SessionCheckpoint),
    SaveStarted(SessionCheckpoint),
    SaveFinished {
        checkpoint: SessionCheckpoint,
        ok: bool,
    },
}
impl From<ProtocolMessage> for HostUpdate {
    fn from(message: ProtocolMessage) -> Self {
        Self::Message(message)
    }
}

struct TurnSave {
    request_id: String,
    run_id: String,
    session_id: String,
    ok: bool,
}

struct ActiveRun {
    root_request_id: String,
    request_id: String,
    phase: Phase,
    context: RunContext,
    inputs: Arc<Mutex<Inputs>>,
    interrupting: bool,
}

struct Host<W> {
    output: W,
    active: Option<ActiveRun>,
    session_id: String,
    options: HostOptions,
    checkpoint: SessionCheckpoint,
    checkpoint_at: &'static str,
    last_turn_save: Option<TurnSave>,
}

pub(crate) enum BatchInput<'a> {
    Root(&'a str),
    Queued(&'a str),
    Settled,
}

pub(crate) enum TurnOutcome {
    Executed { session_id: Option<String> },
    Rejected(runtime::ProtocolError),
}

type AcceptedRun = (String, String, RunContext);

impl<W: Write> Host<W> {
    fn emit(&mut self, message: &ProtocolMessage) -> io::Result<()> {
        let line = message.encode().map_err(io::Error::other)?;
        writeln!(self.output, "{line}")?;
        self.output.flush()
    }

    fn dispatch(
        &mut self,
        message: ProtocolMessage,
        cwd: &std::path::Path,
    ) -> io::Result<Option<AcceptedRun>> {
        match message {
            ProtocolMessage::GetState { request_id, run_id } => {
                self.reply(request_id, run_id, self.try_state()?)?;
                Ok(None)
            }
            ProtocolMessage::GetCapabilities { request_id, run_id } => {
                self.reply(request_id, run_id, self.capabilities())?;
                Ok(None)
            }
            ProtocolMessage::Run {
                request_id,
                session_id: requested_session,
                run_id,
                prompt,
            } => {
                if self.active.is_some() {
                    self.emit(&protocol_error_response(
                        request_id,
                        run_id,
                        "run_active",
                        "a batch is active; use steering/follow_up or wait for agent_settled"
                            .into(),
                    ))?;
                    return Ok(None);
                }
                let context = RunContext::new(
                    requested_session.as_deref().unwrap_or(&self.session_id),
                    run_id,
                    cwd.to_path_buf(),
                );
                self.active = Some(ActiveRun {
                    root_request_id: request_id.clone(),
                    request_id: request_id.clone(),
                    phase: Phase::Preparing,
                    context: context.clone(),
                    inputs: Arc::new(Mutex::new(Inputs::default())),
                    interrupting: false,
                });
                Ok(Some((request_id, prompt, context)))
            }
            ProtocolMessage::Steering {
                request_id,
                run_id,
                prompt,
            } => {
                self.enqueue(request_id, run_id, prompt, true)?;
                Ok(None)
            }
            ProtocolMessage::FollowUp {
                request_id,
                run_id,
                prompt,
            } => {
                self.enqueue(request_id, run_id, prompt, false)?;
                Ok(None)
            }
            ProtocolMessage::Cancel { request_id, run_id } => {
                self.control(request_id, run_id, false)?;
                Ok(None)
            }
            ProtocolMessage::Interrupt { request_id, run_id } => {
                self.control(request_id, run_id, true)?;
                Ok(None)
            }
            ProtocolMessage::Event {
                request_id, run_id, ..
            }
            | ProtocolMessage::Response {
                request_id, run_id, ..
            } => {
                self.emit(&protocol_error_response(
                    request_id,
                    run_id,
                    "unsupported_message",
                    "JSONL host accepts run, cancel, steering, follow_up, interrupt, get_state and get_capabilities messages"
                        .into(),
                ))?;
                Ok(None)
            }
        }
    }

    fn reply(
        &mut self,
        request_id: String,
        run_id: String,
        result: serde_json::Value,
    ) -> io::Result<()> {
        self.emit(&ProtocolMessage::Response {
            request_id,
            run_id,
            ok: true,
            result: Some(result),
            error: None,
        })
    }

    #[cfg(test)]
    fn state(&self) -> serde_json::Value {
        self.try_state().expect("healthy inputs")
    }

    fn try_state(&self) -> io::Result<serde_json::Value> {
        let inputs = self
            .active
            .as_ref()
            .map(|active| lock_inputs(&active.inputs))
            .transpose()?;
        let mut state = serde_json::json!({
            "scope": "host_and_runtime_checkpoints",
            "busy": self.active.is_some(),
            "active": self.active.as_ref().map(|active| serde_json::json!({
                "root_request_id": active.root_request_id,
                "request_id": active.request_id,
                "run_id": active.context.run_id(),
                "phase": active.phase.as_str(),
                "pending_turns": inputs.as_ref().expect("active inputs").queue.len(),
                "cancellation_requested": active.context.is_cancelled(),
                "interrupting": active.interrupting,
            })),
            "session_checkpoint": {
                "freshness": "checkpoint_only",
                "observed_at": self.checkpoint_at,
                "session_id": self.checkpoint.session_id,
                "active_entry_id": self.checkpoint.active_entry_id,
                "message_count": self.checkpoint.message_count,
                "archived_message_count": self.checkpoint.archived_message_count,
            },
            "last_turn_save": self.last_turn_save.as_ref().map(|save| serde_json::json!({
                "request_id": save.request_id, "run_id": save.run_id,
                "session_id": save.session_id, "ok": save.ok,
            })),
        });
        if self.options.inner_steering {
            if let Some(inputs) = &inputs {
                state["active"]["transferred_inputs"] = serde_json::json!(inputs.transferred.len());
                state["active"]["unresolved_inputs"] =
                    serde_json::json!(inputs.queue.len() + inputs.transferred.len());
            }
        }
        Ok(state)
    }

    fn capabilities(&self) -> serde_json::Value {
        let mut events = vec![
            "agent_start",
            "agent_end",
            "agent_settled",
            "turn_queued",
            "tool_start",
            "tool_end",
        ];
        if self.options.stream_events {
            events.extend(["text_delta", "turn_start", "turn_end"]);
        }
        if self.options.inner_steering {
            events.push("steering_recorded");
        }
        let mut capabilities = serde_json::json!({
            "protocol_version": 1,
            "commands": ["run", "cancel", "steering", "follow_up", "interrupt", "get_state", "get_capabilities"],
            "events": events,
            "max_pending_turns": MAX_PENDING_TURNS,
            "parallel_batches": false,
            "session_routing": if self.options.session_store { "existing_managed_id" } else { "metadata" },
            "project_scope": "fixed_startup_project",
            "named_session_creation": false,
            "arbitrary_session_paths": false,
            "stream_events": self.options.stream_events,
            "steering_boundary": if self.options.inner_steering { "between_assistant_tool_iterations" } else { "between_run_turns" },
            "state_scope": "host_and_runtime_checkpoints",
            "history_api": false,
            "wire_run_deadline": false,
            "interactive_permission_approval": false,
            "concurrent_session_writers": false,
        });
        if self.options.inner_steering {
            capabilities["max_outstanding_inputs"] = serde_json::json!(MAX_PENDING_TURNS);
            capabilities["outstanding_scope"] =
                serde_json::json!("queued_and_transferred_excluding_current_owner");
        }
        capabilities
    }

    fn update(&mut self, update: HostUpdate) -> io::Result<()> {
        let (checkpoint, phase, observed_at) = match update {
            HostUpdate::Message(message) => return self.emit(&message),
            HostUpdate::SteeringRecorded => return self.record_steering(),
            HostUpdate::TurnFinished(completion) => return self.complete_turn(completion),
            HostUpdate::TurnStarted(checkpoint) => (checkpoint, Phase::Running, "turn_start"),
            HostUpdate::SaveStarted(checkpoint) => (checkpoint, Phase::Saving, "before_save"),
            HostUpdate::SaveFinished { checkpoint, ok } => {
                let active = self
                    .active
                    .as_ref()
                    .ok_or_else(|| io::Error::other("checkpoint without active batch"))?;
                self.last_turn_save = Some(TurnSave {
                    request_id: active.request_id.clone(),
                    run_id: active.context.run_id().into(),
                    session_id: checkpoint.session_id.clone(),
                    ok,
                });
                (checkpoint, Phase::Finishing, "after_save")
            }
        };
        let active = self
            .active
            .as_mut()
            .ok_or_else(|| io::Error::other("checkpoint without active batch"))?;
        active.phase = phase;
        self.checkpoint = checkpoint;
        self.checkpoint_at = observed_at;
        Ok(())
    }

    fn enqueue(
        &mut self,
        request_id: String,
        run_id: String,
        prompt: String,
        steering: bool,
    ) -> io::Result<()> {
        let error = match self
            .active
            .as_ref()
            .filter(|active| active.context.run_id() == run_id)
        {
            None => Some(("run_not_active", "no matching active batch")),
            Some(active) if active.interrupting => {
                Some(("run_interrupting", "batch is being interrupted"))
            }
            Some(active)
                if {
                    let inputs = lock_inputs(&active.inputs)?;
                    inputs.queue.len() + inputs.transferred.len() >= MAX_PENDING_TURNS
                } =>
            {
                Some(("queue_full", "pending turn limit is 64"))
            }
            Some(_) => None,
        };
        if let Some((code, message)) = error {
            return self.emit(&protocol_error_response(
                request_id,
                run_id,
                code,
                message.into(),
            ));
        }
        // Publish input before acknowledgement while holding the host lock.
        // Polling only needs the input lock; all subsequent wire output waits
        // for this acknowledgement, never while holding the input lock.
        {
            let active = self.active.as_ref().expect("validated active batch");
            let mut inputs = lock_inputs(&active.inputs)?;
            let turn = PendingTurn {
                request_id: request_id.clone(),
                prompt,
            };
            if steering {
                inputs.queue.enqueue_steering(turn);
            } else {
                inputs.queue.enqueue_follow_up(turn);
            }
        }
        // A queue event acknowledges acceptance; each request still gets exactly
        // one terminal response when executed or discarded (never two responses).
        self.emit(&ProtocolMessage::Event {
            request_id: request_id.clone(),
            run_id,
            version: 1,
            event: ProtocolEvent::TurnQueued {
                kind: if steering { "steering" } else { "follow_up" }.into(),
            },
        })?;
        Ok(())
    }

    fn control(&mut self, request_id: String, run_id: String, interrupt: bool) -> io::Result<()> {
        let Some(active) = self
            .active
            .as_mut()
            .filter(|active| active.context.run_id() == run_id)
        else {
            return self.emit(&protocol_error_response(
                request_id,
                run_id,
                "cancel_not_active",
                "no matching active run".into(),
            ));
        };
        let context = active.context.clone();
        let discarded = if interrupt {
            active.interrupting = true;
            let mut inputs = lock_inputs(&active.inputs)?;
            inputs.queue.interrupt();
            inputs.queue.discard_pending()
        } else {
            Vec::new()
        };
        // Acknowledge before waking the runtime; settlement and controls share
        // this lock so they cannot race a replacement context into cancellation.
        let result = self.emit(&ProtocolMessage::Response {
            request_id,
            run_id: run_id.clone(),
            ok: true,
            result: Some(if interrupt {
                serde_json::json!({"cancel_requested":true, "queue_cleared":true})
            } else {
                serde_json::json!({"cancel_requested":true})
            }),
            error: None,
        });
        context.cancel();
        result?;
        for turn in discarded {
            self.emit(&protocol_error_response(
                turn.into_input().request_id,
                run_id.clone(),
                "interrupted",
                "queued turn discarded by interrupt".into(),
            ))?;
        }
        Ok(())
    }

    fn advance(&mut self) -> io::Result<Option<AcceptedRun>> {
        let active = self.active.as_mut().expect("finishing accepted batch");
        let mut inputs = lock_inputs(&active.inputs)?;
        if !inputs.transferred.is_empty() {
            return Err(io::Error::other("cannot advance unfinalized steering"));
        }
        if let Some(next) = inputs.queue.drain_next() {
            let next = next.into_input();
            // Cancel affects a single turn. Pending work gets a fresh token;
            // interrupt instead discards it through the runtime queue.
            active.context = RunContext::new(
                active.context.session_id(),
                active.context.run_id(),
                active.context.cwd().to_path_buf(),
            );
            active.request_id.clone_from(&next.request_id);
            active.phase = Phase::Preparing;
            return Ok(Some((next.request_id, next.prompt, active.context.clone())));
        }
        drop(inputs);
        let settled = ProtocolMessage::Event {
            request_id: active.root_request_id.clone(),
            run_id: active.context.run_id().into(),
            version: 1,
            event: ProtocolEvent::AgentSettled,
        };
        self.emit(&settled)?;
        self.active = None;
        Ok(None)
    }

    fn reject_batch(&mut self, request_id: &str, error: &runtime::ProtocolError) -> io::Result<()> {
        let active = self.active.as_mut().expect("rejecting accepted batch");
        let run_id = active.context.run_id().to_owned();
        let root_request_id = active.root_request_id.clone();
        let discarded = lock_inputs(&active.inputs)?.queue.discard_pending();
        for id in std::iter::once(request_id.to_owned()).chain(
            discarded
                .into_iter()
                .map(|turn| turn.into_input().request_id),
        ) {
            self.emit(&protocol_error_response(
                id,
                run_id.clone(),
                &error.code,
                error.message.clone(),
            ))?;
        }
        self.emit(&ProtocolMessage::Event {
            request_id: root_request_id,
            run_id,
            version: 1,
            event: ProtocolEvent::AgentSettled,
        })?;
        self.active = None;
        Ok(())
    }

    fn abort_input(&mut self) -> io::Result<()> {
        if let Some(active) = self.active.as_mut() {
            active.interrupting = true;
            active.context.cancel();
            let run_id = active.context.run_id().to_owned();
            let discarded = {
                let mut inputs = lock_inputs(&active.inputs)?;
                inputs.queue.interrupt();
                inputs.queue.discard_pending()
            };
            for turn in discarded {
                self.emit(&protocol_error_response(
                    turn.into_input().request_id,
                    run_id.clone(),
                    "input_error",
                    "queued turn discarded after input failure".into(),
                ))?;
            }
        }
        Ok(())
    }
}

fn lock_host<W>(host: &Mutex<Host<W>>) -> io::Result<std::sync::MutexGuard<'_, Host<W>>> {
    host.lock()
        .map_err(|_| io::Error::other("JSONL host lock poisoned"))
}

/// EOF drains accepted work; malformed input aborts the active batch.
/// Parsing errors are stderr diagnostics, never echoed to stdout.
pub(crate) fn serve<R, W, F>(
    input: R,
    output: W,
    checkpoint: SessionCheckpoint,
    cwd: PathBuf,
    options: HostOptions,
    mut run: F,
) -> io::Result<()>
where
    R: BufRead + Send + 'static,
    W: Write + Send + 'static,
    F: FnMut(
        &str,
        BatchInput<'_>,
        &RunContext,
        &mut dyn FnMut(HostUpdate) -> io::Result<()>,
        &mut dyn FnMut() -> Option<String>,
    ) -> io::Result<TurnOutcome>,
{
    let host = Arc::new(Mutex::new(Host {
        output,
        active: None,
        session_id: checkpoint.session_id.clone(),
        checkpoint,
        checkpoint_at: "startup",
        last_turn_save: None,
        options,
    }));
    let reader_host = Arc::clone(&host);
    let (sender, receiver) = mpsc::channel();
    // Only root runs enter the channel. Controls and queued work are handled
    // directly under the host lock, never blocked behind a provider request.
    std::thread::spawn(move || {
        if let Err(error) = read_requests(input, &reader_host, &sender, &cwd) {
            if let Ok(mut host) = reader_host.lock() {
                let _ = host.abort_input();
            }
            let _ = sender.send(Err(error));
        }
    });
    for request in receiver {
        let mut next = Some(request?);
        let mut root = true;
        while let Some((request_id, prompt, context)) = next {
            let input = if root {
                root = false;
                BatchInput::Root(&prompt)
            } else {
                BatchInput::Queued(&prompt)
            };
            let inputs = Arc::clone(
                &lock_host(&host)?
                    .active
                    .as_ref()
                    .expect("active batch")
                    .inputs,
            );
            let mut poll_error = None;
            let result = run(
                &request_id,
                input,
                &context,
                &mut |message| lock_host(&host)?.update(message),
                &mut || {
                    if !options.inner_steering {
                        return None;
                    }
                    match poll_steering(&inputs, &context) {
                        Ok(input) => input,
                        Err(error) => {
                            poll_error = Some(error);
                            context.cancel();
                            None
                        }
                    }
                },
            )
            .and_then(|outcome| poll_error.map_or(Ok(outcome), Err));
            if result.is_err() {
                context.cancel();
            }
            let outcome = result?;
            let mut host = lock_host(&host)?;
            match outcome {
                TurnOutcome::Executed { session_id } => {
                    if let Some(id) = session_id {
                        host.session_id = id;
                    }
                }
                TurnOutcome::Rejected(error) => {
                    host.reject_batch(&request_id, &error)?;
                    break;
                }
            }
            let active = host.active.as_ref().expect("active batch");
            let settling = {
                let inputs = lock_inputs(&active.inputs)?;
                inputs.transferred.is_empty()
                    && (inputs.queue.is_empty() || inputs.queue.is_interrupted())
            };
            if settling {
                // Settlement is a runtime notification, not another turn.
                // Hold the scheduling lock until observers and wire settlement
                // complete, so controls cannot add work in between them.
                run(
                    &active.root_request_id,
                    BatchInput::Settled,
                    &active.context,
                    &mut |_| Ok(()),
                    &mut || None,
                )?;
            }
            next = host.advance()?;
        }
    }
    Ok(())
}

fn read_requests<R: BufRead, W: Write>(
    input: R,
    host: &Mutex<Host<W>>,
    sender: &mpsc::Sender<io::Result<AcceptedRun>>,
    cwd: &std::path::Path,
) -> io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let message = ProtocolMessage::decode(&line)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let request = lock_host(host)?.dispatch(message, cwd)?;
        if let Some(request) = request {
            if sender.send(Ok(request)).is_err() {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn reserved_host() -> Host<Vec<u8>> {
        let mut host = Host {
            output: Vec::new(),
            active: None,
            session_id: "session".into(),
            checkpoint: SessionCheckpoint {
                session_id: "session".into(),
                active_entry_id: None,
                message_count: 0,
                archived_message_count: 0,
            },
            checkpoint_at: "startup",
            last_turn_save: None,
            options: HostOptions::default(),
        };
        host.dispatch(
            ProtocolMessage::Run {
                request_id: "root".into(),
                session_id: None,
                run_id: "batch".into(),
                prompt: "root".into(),
            },
            std::path::Path::new("."),
        )
        .expect("reserve");
        host
    }

    fn messages(host: &Host<Vec<u8>>) -> Vec<serde_json::Value> {
        String::from_utf8(host.output.clone())
            .expect("utf8")
            .lines()
            .map(|line| serde_json::from_str(line).expect("JSONL"))
            .collect()
    }

    fn checkpoint(id: &str, count: usize) -> SessionCheckpoint {
        SessionCheckpoint {
            session_id: id.into(),
            active_entry_id: Some(format!("leaf-{count}")),
            message_count: count,
            archived_message_count: 2,
        }
    }

    #[test]
    fn checkpoints_track_actual_runtime_boundaries_and_turn_save_attempts() {
        let mut host = reserved_host();
        assert_eq!(host.state()["active"]["phase"], "preparing");
        assert_eq!(host.state()["session_checkpoint"]["observed_at"], "startup");
        assert!(host.state()["last_turn_save"].is_null());
        host.update(HostUpdate::TurnStarted(checkpoint("selected", 5)))
            .expect("start");
        let started = host.state();
        assert_eq!(started["active"]["request_id"], "root");
        assert_eq!(started["active"]["phase"], "running");
        assert_eq!(started["session_checkpoint"]["session_id"], "selected");
        assert_eq!(started["session_checkpoint"]["message_count"], 5);
        host.update(HostUpdate::SaveStarted(checkpoint("selected", 9)))
            .expect("saving");
        assert_eq!(host.state()["active"]["phase"], "saving");
        assert_eq!(
            host.state()["session_checkpoint"]["observed_at"],
            "before_save"
        );
        host.update(HostUpdate::SaveFinished {
            checkpoint: checkpoint("selected", 9),
            ok: false,
        })
        .expect("save failed");
        let finished = host.state();
        assert_eq!(finished["active"]["phase"], "finishing");
        assert_eq!(finished["session_checkpoint"]["observed_at"], "after_save");
        assert_eq!(finished["session_checkpoint"]["active_entry_id"], "leaf-9");
        assert_eq!(finished["session_checkpoint"]["archived_message_count"], 2);
        assert_eq!(
            finished["last_turn_save"],
            serde_json::json!({"request_id":"root", "run_id":"batch", "session_id":"selected", "ok":false})
        );
        assert_eq!(
            messages(&host),
            Vec::<serde_json::Value>::new(),
            "checkpoints have no wire side effects"
        );
        host.advance().expect("settle");
        assert_eq!(host.state()["busy"], false);
        assert!(host.state()["active"].is_null());
        assert_eq!(
            host.state()["session_checkpoint"],
            finished["session_checkpoint"]
        );
        assert_eq!(host.state()["last_turn_save"], finished["last_turn_save"]);
        assert!(host
            .update(HostUpdate::SaveStarted(checkpoint("invalid", 100)))
            .is_err());
        assert_eq!(
            host.state()["session_checkpoint"],
            finished["session_checkpoint"]
        );
    }

    #[test]
    fn queries_do_not_consume_queue_capacity_or_change_cancellation_and_capabilities() {
        let mut host = reserved_host();
        for n in 0..MAX_PENDING_TURNS {
            host.enqueue(
                format!("follow-{n}"),
                "batch".into(),
                "private prompt".into(),
                false,
            )
            .expect("enqueue");
        }
        let token = host.active.as_ref().expect("active").context.clone();
        for n in 0..128 {
            assert!(host
                .dispatch(
                    ProtocolMessage::GetState {
                        request_id: format!("state-{n}"),
                        run_id: String::new()
                    },
                    std::path::Path::new("does-not-exist")
                )
                .expect("query")
                .is_none());
        }
        assert_eq!(host.state()["active"]["pending_turns"], MAX_PENDING_TURNS);
        assert!(!token.is_cancelled());
        host.control("cancel".into(), "batch".into(), false)
            .expect("cancel");
        assert_eq!(host.state()["active"]["cancellation_requested"], true);
        let next = host.advance().expect("next").expect("queued turn");
        assert_eq!(next.0, "follow-0");
        assert!(!next.2.is_cancelled());
        assert_eq!(host.state()["active"]["request_id"], "follow-0");
        assert_eq!(host.state()["active"]["root_request_id"], "root");
        assert_eq!(host.state()["active"]["cancellation_requested"], false);
        host.control("interrupt".into(), "batch".into(), true)
            .expect("interrupt");
        assert_eq!(host.state()["active"]["interrupting"], true);
        assert_eq!(host.state()["active"]["pending_turns"], 0);
        for enabled in [false, true] {
            host.options = HostOptions {
                session_store: enabled,
                stream_events: enabled,
                inner_steering: false,
            };
            let caps = host.capabilities();
            assert_eq!(caps["max_pending_turns"], MAX_PENDING_TURNS);
            assert_eq!(caps["stream_events"], enabled);
            assert_eq!(
                caps["session_routing"],
                if enabled {
                    "existing_managed_id"
                } else {
                    "metadata"
                }
            );
            assert_eq!(
                caps["events"]
                    .as_array()
                    .expect("events")
                    .contains(&serde_json::json!("text_delta")),
                enabled
            );
        }
        let queries: Vec<_> = messages(&host)
            .into_iter()
            .filter(|m| {
                m["request_id"]
                    .as_str()
                    .is_some_and(|id| id.starts_with("state-"))
            })
            .collect();
        assert_eq!(queries.len(), 128);
        assert!(queries
            .iter()
            .all(|m| m["type"] == "response" && m["ok"] == true));
        assert!(!serde_json::to_string(&queries)
            .expect("state JSON")
            .contains("private prompt"));
    }

    #[test]
    fn routing_rejection_finishes_every_accepted_request_without_fake_turns() {
        let mut host = reserved_host();
        host.enqueue("follow".into(), "batch".into(), "later".into(), false)
            .expect("follow");
        host.enqueue("steer".into(), "batch".into(), "now".into(), true)
            .expect("steer");
        host.reject_batch(
            "root",
            &runtime::ProtocolError {
                code: "session_restore_failed".into(),
                message: "bad tree".into(),
            },
        )
        .expect("reject batch");
        let output = messages(&host);
        for id in ["root", "follow", "steer"] {
            let responses: Vec<_> = output
                .iter()
                .filter(|m| m["type"] == "response" && m["request_id"] == id)
                .collect();
            assert_eq!(responses.len(), 1);
            assert_eq!(responses[0]["error"]["code"], "session_restore_failed");
        }
        assert_eq!(
            output
                .iter()
                .filter(|m| m["event"]["event"] == "agent_settled")
                .count(),
            1
        );
        assert!(!output.iter().any(|m| matches!(
            m["event"]["event"].as_str(),
            Some("agent_start" | "agent_end")
        )));
        assert!(host.active.is_none());
        assert_eq!(host.session_id, "session");
    }

    #[test]
    fn interrupt_rejects_late_work_until_settlement() {
        let mut host = reserved_host();
        host.enqueue("pending".into(), "batch".into(), "later".into(), false)
            .expect("enqueue");
        let token = host.active.as_ref().expect("active").context.clone();
        host.control("stop".into(), "batch".into(), true)
            .expect("interrupt");
        assert!(token.is_cancelled());
        host.enqueue("late".into(), "batch".into(), "never".into(), true)
            .expect("rejection");
        assert!(host.advance().expect("settle").is_none());
        let values = messages(&host);
        assert!(values
            .iter()
            .any(|m| m["request_id"] == "late" && m["error"]["code"] == "run_interrupting"));
        assert!(values
            .iter()
            .any(|m| m["request_id"] == "pending" && m["error"]["code"] == "interrupted"));
        assert_eq!(
            values.last().expect("last")["event"]["event"],
            "agent_settled"
        );
        assert!(host.active.is_none());
    }

    #[test]
    fn queue_accepted_at_end_boundary_prevents_premature_settlement() {
        let mut host = reserved_host();
        host.emit(&ProtocolMessage::Event {
            request_id: "root".into(),
            run_id: "batch".into(),
            version: 1,
            event: ProtocolEvent::AgentEnd { ok: true },
        })
        .expect("end");
        host.enqueue("next".into(), "batch".into(), "follow up".into(), false)
            .expect("enqueue");
        let next = host.advance().expect("advance").expect("queued work");
        assert_eq!(next.0, "next");
        assert!(!next.2.is_cancelled());
        assert!(!messages(&host)
            .iter()
            .any(|m| m["event"]["event"] == "agent_settled"));
        assert!(host.advance().expect("settle").is_none());
        assert_eq!(
            messages(&host)
                .iter()
                .filter(|m| m["event"]["event"] == "agent_settled")
                .count(),
            1
        );
    }
}
