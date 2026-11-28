use super::batch::notice;
use super::control::{Accepted, Controller, InputKind};
use super::Work;
use crate::input::{LineEditor, ReadOutcome};
use commands::SlashCommand;
use std::io::{self, Write};
use std::sync::mpsc::Sender;

pub(super) const HELP: &str = "REPL: busy text queues a follow-up; /steer <text> injects at an iteration boundary; /follow-up <text> queues independently.\n/cancel keeps pending inputs; /stop discards pending inputs; /queue inspects input ownership.\nApproval ONLY via /approve <id> or /deny <id>. /exit interrupts; EOF drains accepted inputs (approvals denied).";
enum LineResult {
    Accepted,
    Handled,
    Exit,
}
struct InputOwnerGuard {
    control: Controller,
    normal: bool,
}
impl Drop for InputOwnerGuard {
    fn drop(&mut self) {
        if !self.normal {
            let _ = self.control.close_input(false);
        }
    }
}

pub(super) fn run(control: &Controller, tx: &Sender<Work>) {
    let mut guard = InputOwnerGuard {
        control: control.clone(),
        normal: false,
    };
    let mut candidates = crate::slash_command_completion_candidates();
    candidates.extend(
        [
            "/steer",
            "/follow-up",
            "/cancel",
            "/stop",
            "/queue",
            "/approve",
            "/deny",
        ]
        .map(str::to_owned),
    );
    let mut editor = LineEditor::new("> ", candidates);
    let result = read_loop(&mut editor, control, tx);
    if let Err(error) = result {
        let _ = control.close_input(false);
        let _ = tx.send(Work::InputError(error.to_string()));
    } else {
        guard.normal = true;
    }
}
fn read_loop(editor: &mut LineEditor, control: &Controller, tx: &Sender<Work>) -> io::Result<()> {
    loop {
        match editor.read_line()? {
            ReadOutcome::Submit(line) => {
                match submit(control, tx, line.trim(), &mut io::stdout()) {
                    Ok(LineResult::Accepted) => editor.push_history(line),
                    Ok(LineResult::Handled) => {}
                    Ok(LineResult::Exit) => return Ok(()),
                    Err(error) => notice(&mut io::stderr(), &format!("[not accepted: {error}]"))?,
                }
            }
            ReadOutcome::Cancel => {}
            ReadOutcome::Interrupt => {
                if control.is_busy().map_err(io::Error::other)? {
                    control.cancel().map_err(io::Error::other)?;
                    notice(&mut io::stdout(), "[cancel requested; pending inputs kept]")?;
                } else {
                    exit(control, tx, false, &mut io::stdout()).map_err(io::Error::other)?;
                    return Ok(());
                }
            }
            ReadOutcome::Exit => {
                exit(control, tx, true, &mut io::stdout()).map_err(io::Error::other)?;
                return Ok(());
            }
        }
    }
}
fn exit(
    control: &Controller,
    tx: &Sender<Work>,
    drain: bool,
    output: &mut dyn Write,
) -> Result<(), String> {
    control.close_input(drain)?;
    // Wake the host even if reporting discarded receipts fails.
    tx.send(Work::Exit).map_err(|error| error.to_string())?;
    if let Err(error) = notice(output, "[exit requested; waiting for canonical save]") {
        let _ = notice(
            &mut io::stderr(),
            &format!("Exit notice output failed: {error}"),
        );
    }
    Ok(())
}
fn submit(
    control: &Controller,
    tx: &Sender<Work>,
    line: &str,
    output: &mut dyn Write,
) -> Result<LineResult, String> {
    if line.is_empty() {
        return Ok(LineResult::Handled);
    }
    let command = line.split_whitespace().next().expect("nonempty line");
    let tail = line[command.len()..].trim();
    match command {
        "/exit" | "/quit" => {
            require_empty(tail)?;
            exit(control, tx, false, output)?;
            Ok(LineResult::Exit)
        }
        "/cancel" => {
            require_empty(tail)?;
            control.cancel()?;
            notice(output, "[cancel requested; pending inputs kept]")
                .map_err(|error| error.to_string())?;
            Ok(LineResult::Handled)
        }
        "/stop" => {
            require_empty(tail)?;
            control.stop()?;
            notice(output, "[stop requested; pending inputs discarded]")
                .map_err(|error| error.to_string())?;
            Ok(LineResult::Handled)
        }
        "/queue" => {
            require_empty(tail)?;
            notice(output, &format!("[queue {}]", control.queue_status()?))
                .map_err(|error| error.to_string())?;
            Ok(LineResult::Handled)
        }
        "/approve" | "/deny" => {
            let id = tail
                .parse::<u64>()
                .map_err(|_| "Usage: /approve <id> or /deny <id>".to_string())?;
            control.answer_approval(id, command == "/approve")?;
            notice(output, &format!("[approval {id} reply sent]"))
                .map_err(|error| error.to_string())?;
            Ok(LineResult::Handled)
        }
        "/steer" | "/follow-up" => {
            if tail.is_empty() {
                return Err("Usage: /steer <text> or /follow-up <text>".into());
            }
            accept(
                control,
                tx,
                tail,
                Some(if command == "/steer" {
                    InputKind::Steering
                } else {
                    InputKind::FollowUp
                }),
                output,
            )
        }
        "/help" if control.is_busy()? => {
            notice(output, HELP).map_err(|error| error.to_string())?;
            Ok(LineResult::Handled)
        }
        _ => {
            if let Some(command) = SlashCommand::parse(line) {
                control.begin_command()?;
                tx.send(Work::Command(command))
                    .map_err(|error| error.to_string())?;
                Ok(LineResult::Handled)
            } else {
                accept(control, tx, line, None, output)
            }
        }
    }
}
fn require_empty(tail: &str) -> Result<(), String> {
    if tail.is_empty() {
        Ok(())
    } else {
        Err("This control command takes no arguments".into())
    }
}
fn accept(
    control: &Controller,
    tx: &Sender<Work>,
    text: &str,
    kind: Option<InputKind>,
    output: &mut dyn Write,
) -> Result<LineResult, String> {
    match control.accept(text.into(), kind)? {
        Accepted::Root(input) => {
            tx.send(Work::Turn(input))
                .map_err(|error| error.to_string())?;
        }
        Accepted::Queued { id, kind } => {
            notice(output, &format!("[queued {id} {kind:?}]"))
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(LineResult::Accepted)
}

#[cfg(test)]
#[path = "reader_tests.rs"]
mod tests;
