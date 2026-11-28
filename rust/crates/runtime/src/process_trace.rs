//! Opt-in, content-free process lifecycle diagnostics. Never writes to stdout.
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

pub(crate) struct ProcessTrace {
    enabled: bool,
    id: u64,
    started: Instant,
}

impl ProcessTrace {
    pub(crate) fn new() -> Self {
        Self::with_enabled(Self::is_enabled(
            std::env::var_os("TOY_PROCESS_TRACE").as_deref(),
        ))
    }

    fn is_enabled(value: Option<&std::ffi::OsStr>) -> bool {
        value.is_some_and(|value| value == "1")
    }

    fn with_enabled(enabled: bool) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            enabled,
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            started: Instant::now(),
        }
    }

    pub(crate) fn record(&self, stage: &'static str, child_pid: Option<u32>) {
        // Diagnostics must not turn a closed stderr pipe into a runtime panic.
        if self.enabled {
            let _ = self.record_to(stage, child_pid, &mut io::stderr().lock());
        }
    }

    #[cfg(windows)]
    pub(crate) fn record_exit(
        &self,
        stage: &'static str,
        child_pid: Option<u32>,
        exit_code: Option<i32>,
    ) {
        if self.enabled {
            let _ = self.write_event(stage, child_pid, exit_code, &mut io::stderr().lock());
        }
    }

    fn record_to(
        &self,
        stage: &'static str,
        child_pid: Option<u32>,
        writer: &mut impl Write,
    ) -> io::Result<()> {
        self.write_event(stage, child_pid, None, writer)
    }

    fn write_event(
        &self,
        stage: &'static str,
        child_pid: Option<u32>,
        exit_code: Option<i32>,
        writer: &mut impl Write,
    ) -> io::Result<()> {
        if self.enabled {
            let event = serde_json::json!({
                "kind": "toy.process_trace", "trace_id": self.id,
                "host_pid": std::process::id(), "child_pid": child_pid, "exit_code": exit_code,
                "stage": stage,
                "elapsed_ms": u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX),
            });
            serde_json::to_writer(&mut *writer, &event)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::ProcessTrace;
    use serde_json::Value;

    #[test]
    fn tracing_requires_explicit_one() {
        use std::ffi::OsStr;
        assert!(!ProcessTrace::is_enabled(None));
        for value in ["", "0", "true", "yes", "1\n", " 1"] {
            assert!(!ProcessTrace::is_enabled(Some(OsStr::new(value))));
        }
        assert!(ProcessTrace::is_enabled(Some(OsStr::new("1"))));
    }

    #[test]
    fn disabled_trace_writes_nothing() {
        let trace = ProcessTrace::with_enabled(false);
        let mut bytes = Vec::new();
        trace
            .record_to("spawn_begin", None, &mut bytes)
            .expect("disabled");
        assert_eq!(bytes, Vec::<u8>::new());
    }

    #[test]
    fn trace_is_line_framed_correlated_and_content_free() {
        let trace = ProcessTrace::with_enabled(true);
        let mut bytes = Vec::new();
        trace
            .record_to("spawn_begin", None, &mut bytes)
            .expect("begin");
        trace
            .record_to("spawn_done", Some(1234), &mut bytes)
            .expect("done");
        let text = String::from_utf8(bytes).expect("utf8");
        assert!(text.ends_with('\n'));
        let events: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("json"))
            .collect();
        assert_eq!(events.len(), 2);
        let mut keys: Vec<_> = events[0]
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "child_pid",
                "elapsed_ms",
                "exit_code",
                "host_pid",
                "kind",
                "stage",
                "trace_id"
            ]
        );
        assert_eq!(events[0]["trace_id"], events[1]["trace_id"]);
        assert_eq!(events[0]["child_pid"], Value::Null);
        assert_eq!(events[1]["child_pid"], 1234);
        assert_eq!(events[0]["stage"], "spawn_begin");
        assert_eq!(events[1]["stage"], "spawn_done");
        assert!(events[0]["elapsed_ms"].as_u64() <= events[1]["elapsed_ms"].as_u64());
        let mut exit_bytes = Vec::new();
        trace
            .write_event(
                "helper_wait_nonzero",
                Some(1234),
                Some(255),
                &mut exit_bytes,
            )
            .expect("exit event");
        let exit: Value = serde_json::from_slice(&exit_bytes).expect("exit JSON");
        assert_eq!(exit["exit_code"], 255);
        assert_eq!(exit["trace_id"], events[0]["trace_id"]);
    }

    #[test]
    fn broken_diagnostic_sink_is_an_io_error_not_a_panic() {
        let trace = ProcessTrace::with_enabled(true);
        let mut sink = std::io::Cursor::new([0_u8; 0]);
        assert!(trace.record_to("spawn_begin", None, &mut sink).is_err());
    }
}
