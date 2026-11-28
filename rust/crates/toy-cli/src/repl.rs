mod batch;
mod control;
mod reader;
#[cfg(test)]
mod test_support;

use super::{LiveCli, SlashCommand};
pub(crate) use control::Controller;
use control::Input;
use std::io;
use std::sync::mpsc;

enum Work {
    Turn(Input),
    Command(SlashCommand),
    Exit,
    InputError(String),
}

pub(super) fn prompter(
    control: &Controller,
    context: runtime::RunContext,
) -> Box<dyn runtime::PermissionPrompter> {
    Box::new(control::ReplPrompter::new(control.clone(), context))
}

fn finish_command(control: &Controller) -> Result<(), Box<dyn std::error::Error>> {
    control.finish_work()?;
    if let Err(error) = batch::notice(&mut io::stdout(), "[command finished]") {
        let _ = control.close_input(false);
        return Err(error.into());
    }
    Ok(())
}

pub(super) fn run(mut cli: LiveCli) -> Result<(), Box<dyn std::error::Error>> {
    let project_root = std::env::current_dir()?;
    println!("{}", cli.startup_banner());
    println!("{}", reader::HELP);
    let control = Controller::new();
    cli.repl = Some(control.clone());
    let (tx, rx) = mpsc::channel();
    let reader_control = control.clone();
    let reader = std::thread::Builder::new()
        .name("toy-repl-input".into())
        .spawn(move || reader::run(&reader_control, &tx))?;
    let mut needs_checkpoint = false;
    loop {
        match rx.recv() {
            Ok(Work::Turn(first)) => {
                let request = batch::BatchRequest {
                    session_id: cli.session.id.clone(),
                    session_path: cli.session.path.clone(),
                    project_root: project_root.clone(),
                };
                let report = batch::run_batch(
                    &mut cli.runtime,
                    &request,
                    first,
                    &control,
                    &mut io::stdout(),
                );
                needs_checkpoint = report.save_error.is_some();
                if let Some(error) = report.save_error {
                    eprintln!("Session save failed: {error}; canonical memory retained while REPL remains open");
                }
                if let Some(error) = report.fatal_error {
                    // read_line may be blocked; never join it on a fatal output/control path.
                    // Input is fail-closed and canonical persistence was already attempted.
                    eprintln!("REPL input/output control failed: {error}; unconfirmed inputs are unknown. Check canonical history before retry.");
                    return Err(io::Error::other(error).into());
                }
                // run_batch releases its own ownership before publishing
                // settled; clearing it here would erase a newly accepted root.
            }
            Ok(Work::Command(command)) => {
                // Do not let a session/config command discard an unsaved Runtime.
                if needs_checkpoint {
                    if let Err(error) = cli.persist_session() {
                        eprintln!("Command rejected: checkpoint retry failed: {error}");
                        finish_command(&control)?;
                        continue;
                    }
                    needs_checkpoint = false;
                }
                let result = cli.handle_repl_command(command);
                if !matches!(&result, Ok(false)) {
                    if let Err(error) = cli.persist_session() {
                        needs_checkpoint = true;
                        eprintln!("Session save failed: {error}");
                    }
                }
                if let Err(error) = result {
                    eprintln!("Command failed: {error}");
                }
                finish_command(&control)?;
            }
            Ok(Work::Exit) => {
                let saved = cli.persist_session();
                reader
                    .join()
                    .map_err(|_| io::Error::other("REPL input owner panicked"))?;
                return saved;
            }
            Ok(Work::InputError(error)) => {
                let saved = cli.persist_session();
                let _ = reader.join();
                saved?;
                return Err(io::Error::other(error).into());
            }
            Err(_) => {
                cli.persist_session()?;
                let _ = reader.join();
                return Err(io::Error::other("REPL input owner disconnected").into());
            }
        }
    }
}
