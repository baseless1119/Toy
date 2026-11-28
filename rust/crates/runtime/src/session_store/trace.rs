//! Opt-in failure diagnostics, never an alternative history or error channel.

use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::Path;

use serde_json::json;

const PATH_LIMIT: usize = 512;
const ERROR_LIMIT: usize = 256;

pub(super) fn io<T>(
    stage: &'static str,
    destination: &Path,
    temporary_file: Option<&Path>,
    result: io::Result<T>,
) -> io::Result<T> {
    result.inspect_err(|error| {
        if enabled(std::env::var_os("TOY_SESSION_TRACE").as_deref()) {
            // Failure of diagnostics must never replace the original I/O error.
            let _ = write_failure(
                &mut io::stderr().lock(),
                stage,
                destination,
                temporary_file,
                error,
            );
        }
    })
}

fn enabled(value: Option<&OsStr>) -> bool {
    value == Some(OsStr::new("1"))
}

fn bounded(value: &str, limit: usize) -> (String, bool) {
    let mut chars = value.chars();
    let text = chars.by_ref().take(limit).collect();
    (text, chars.next().is_some())
}

fn write_failure(
    output: &mut impl Write,
    stage: &str,
    destination: &Path,
    temporary_file: Option<&Path>,
    error: &io::Error,
) -> io::Result<()> {
    let (destination, destination_truncated) = bounded(&destination.to_string_lossy(), PATH_LIMIT);
    let temporary = temporary_file.map(|path| bounded(&path.to_string_lossy(), PATH_LIMIT));
    let (message, message_truncated) = bounded(&error.to_string(), ERROR_LIMIT);
    let record = json!({
        "type": "session_io_failure",
        "stage": stage,
        "pid": std::process::id(),
        "destination": destination,
        "destination_truncated": destination_truncated,
        "temporary_file": temporary.as_ref().map(|(text, _)| text),
        "temporary_file_truncated": temporary.as_ref().is_some_and(|(_, truncated)| *truncated),
        "io_kind": format!("{:?}", error.kind()),
        "os_code": error.raw_os_error(),
        "error": message,
        "error_truncated": message_truncated,
    });
    writeln!(output, "{record}")
}

#[cfg(test)]
mod tests;
