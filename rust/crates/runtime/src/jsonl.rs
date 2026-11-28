use std::io::{self, BufRead, Write};

use crate::protocol::ProtocolMessage;

/// Serves newline-delimited protocol messages over arbitrary stdin/stdout-like
/// streams. The runtime owns framing; hosts provide the request handler.
pub fn serve_jsonl<R, W, F>(reader: R, mut writer: W, mut handler: F) -> io::Result<()>
where
    R: BufRead,
    W: Write,
    F: FnMut(ProtocolMessage) -> Vec<ProtocolMessage>,
{
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let message = ProtocolMessage::decode(&line).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid JSONL message: {error}"),
            )
        })?;
        for response in handler(message) {
            let encoded = response.encode().map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("cannot encode response: {error}"),
                )
            })?;
            writer.write_all(encoded.as_bytes())?;
            writer.write_all(b"\n")?;
        }
        writer.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::serve_jsonl;
    use crate::protocol::{ProtocolError, ProtocolMessage};

    #[test]
    fn serves_multiple_lines_and_flushes_responses() {
        let input = concat!(
            "\n",
            "{\"type\":\"cancel\",\"request_id\":\"r1\",\"run_id\":\"run1\"}\n",
            "{\"type\":\"cancel\",\"request_id\":\"r2\",\"run_id\":\"run2\"}\n"
        );
        let mut output = Vec::new();
        serve_jsonl(Cursor::new(input), &mut output, |message| match message {
            ProtocolMessage::Cancel { request_id, run_id } => vec![ProtocolMessage::Response {
                request_id,
                run_id,
                ok: false,
                result: None,
                error: Some(ProtocolError {
                    code: "cancelled".into(),
                    message: "stopped".into(),
                }),
            }],
            _ => Vec::new(),
        })
        .expect("serve");
        let lines = String::from_utf8(output).expect("utf8");
        assert_eq!(lines.lines().count(), 2);
        assert!(lines.lines().all(|line| !line.is_empty()));
    }

    #[test]
    fn rejects_malformed_input_without_writing_stdout() {
        let mut output = Vec::new();
        let error = serve_jsonl(Cursor::new("not-json\n"), &mut output, |_| Vec::new())
            .expect_err("invalid input");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(output, Vec::<u8>::new());
    }
}
