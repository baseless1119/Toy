use super::control::{Controller, Input, InputId, ReplPrompter};
use runtime::{ApiClient, ConversationRuntime, RunContext, ToolExecutor};
use std::io::{self, Write};
use std::path::PathBuf;

pub(super) struct BatchRequest {
    pub session_id: String,
    pub session_path: PathBuf,
    pub project_root: PathBuf,
}
pub(super) struct BatchReport {
    pub save_error: Option<String>,
    pub fatal_error: Option<String>,
}

pub(super) fn notice(output: &mut dyn Write, text: &str) -> io::Result<()> {
    writeln!(output, "{text}")?;
    output.flush()
}
pub(super) fn discarded(output: &mut dyn Write, ids: &[InputId]) -> io::Result<()> {
    for id in ids {
        notice(output, &format!("[discarded {id}; not executed]"))?;
    }
    Ok(())
}
fn context(request: &BatchRequest) -> RunContext {
    RunContext::new(
        request.session_id.clone(),
        format!("repl-{}", std::process::id()),
        request.project_root.clone(),
    )
}

pub(super) fn run_batch<C: ApiClient, T: ToolExecutor>(
    runtime: &mut ConversationRuntime<C, T>,
    request: &BatchRequest,
    first: Input,
    control: &Controller,
    output: &mut dyn Write,
) -> BatchReport {
    let mut owner = first;
    let mut report;
    loop {
        report = run_owner(runtime, request, owner, control, output);
        if report.fatal_error.is_some() {
            break;
        }
        match control.advance() {
            Ok(Some(next)) => owner = next,
            Ok(None) => break,
            Err(error) => {
                report.fatal_error = Some(error);
                break;
            }
        }
    }
    if report.fatal_error.is_some() {
        let _ = control.close_input(false);
    }
    // Only the Runtime owner publishes terminal dispositions. Once advance
    // reports None (or fatal close), no new pending item can race this drain.
    // A reader-side stop must not publish discarded receipts after settled.
    let published = control
        .take_discarded()
        .and_then(|ids| discarded(output, &ids).map_err(|error| error.to_string()));
    if let Err(error) = published {
        report.fatal_error = Some(error);
        let _ = control.close_input(false);
    }
    runtime.notify_settled(&context(request), &mut |_| {});
    // Publish idle before the notice can wake the input owner. The caller must
    // not clear ownership again: a new root may already exist when we return.
    if let Err(error) = control.finish_work() {
        report.fatal_error = Some(error);
        let _ = control.close_input(false);
    }
    if let Err(error) = notice(output, "[settled]") {
        report.fatal_error = Some(error.to_string());
        let _ = control.close_input(false);
    }
    report
}
fn run_owner<C: ApiClient, T: ToolExecutor>(
    runtime: &mut ConversationRuntime<C, T>,
    request: &BatchRequest,
    owner: Input,
    control: &Controller,
    output: &mut dyn Write,
) -> BatchReport {
    let token = match control.token() {
        Ok(token) => token,
        Err(error) => {
            let save_error = runtime
                .save_session_state_to_path(&request.session_path)
                .err()
                .map(|error| error.to_string());
            let _ = notice(output, &format!("[finished owner={} status=error: {}; unconfirmed inputs unknown; check canonical before retry]", owner.id, save_error.as_ref().unwrap_or(&error)));
            return BatchReport {
                save_error,
                fatal_error: Some(error),
            };
        }
    };
    let context = context(request).with_cancellation(token);
    let mut output_error = notice(output, &format!("[owner {} started]", owner.id))
        .err()
        .map(|error| error.to_string());
    if output_error.is_some() {
        context.cancel();
    }
    let mut prompter = ReplPrompter::new(control.clone(), context.clone());
    let mut incorporated = Vec::new();
    let mut poll_error = None;
    let result = runtime.run_turn_in_batch_with_steering(
        owner.text,
        Some(&mut prompter),
        &context,
        &mut |_| {},
        &mut || match control.poll() {
            Ok(Some(input)) => {
                incorporated.push(input.id);
                Some(input.text)
            }
            Ok(None) => None,
            Err(error) => {
                poll_error = Some(error);
                context.cancel();
                None
            }
        },
    );
    for id in &incorporated {
        if let Err(error) = notice(
            output,
            &format!("[recorded {id} owner={}; not saved]", owner.id),
        ) {
            output_error = Some(error.to_string());
        }
    }
    // No observation, control or output failure may skip canonical persistence.
    let save_error = runtime
        .save_session_state_to_path(&request.session_path)
        .err()
        .map(|error| error.to_string());
    let runtime_error = poll_error.or_else(|| result.as_ref().err().map(ToString::to_string));
    let frozen = control.freeze(runtime_error, save_error.as_deref());
    let lock_error = frozen.as_ref().err().cloned();
    let error = frozen.unwrap_or_else(|error| save_error.clone().or(Some(error)));
    let status = error.map_or_else(|| "ok".into(), |error| format!("error: {error}"));
    if let Err(error) = notice(
        output,
        &format!(
            "[finished owner={} incorporated={incorporated:?} status={status}]",
            owner.id
        ),
    ) {
        output_error = Some(error.to_string());
    }
    if let Ok(summary) = result {
        if let Some(compaction) = summary.auto_compaction {
            if let Err(error) = notice(
                output,
                &super::super::format_auto_compaction_notice(compaction.removed_message_count),
            ) {
                output_error = Some(error.to_string());
            }
        }
    }
    BatchReport {
        save_error,
        fatal_error: lock_error.or(output_error),
    }
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "batch_settlement_tests.rs"]
mod settlement_tests;
