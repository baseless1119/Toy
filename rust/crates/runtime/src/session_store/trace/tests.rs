use super::*;
use std::path::PathBuf;
use std::process::{Output, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

const TEST: &str =
    "session_store::trace::tests::real_save_failure_keeps_native_error_and_optional_stderr";
const BODY: &str = "session-body-must-not-be-in-diagnostics";

#[test]
fn only_exact_one_enables_trace() {
    assert!(!enabled(None));
    for value in ["", "0", "true", " 1", "1 ", "01"] {
        assert!(!enabled(Some(OsStr::new(value))));
    }
    assert!(enabled(Some(OsStr::new("1"))));
}

#[test]
fn record_is_bounded_escaped_and_does_not_read_path_contents() {
    let path = "中文\n\"\\\t".repeat(600);
    let error = io::Error::new(io::ErrorKind::PermissionDenied, "bad\n".repeat(600));
    let mut output = Vec::new();
    write_failure(
        &mut output,
        "replace",
        Path::new(&path),
        Some(Path::new(&path)),
        &error,
    )
    .expect("record");
    assert!(output.len() < 16 * 1024);
    let text = std::str::from_utf8(&output).expect("UTF8 JSON");
    assert_eq!(text.lines().count(), 1);
    assert!(text.ends_with('\n'));
    let record: serde_json::Value = serde_json::from_slice(&output).expect("single JSON record");
    assert_eq!(record["type"], "session_io_failure");
    assert_eq!(record["stage"], "replace");
    assert_eq!(record["io_kind"], "PermissionDenied");
    assert_eq!(record["os_code"], serde_json::Value::Null);
    for (field, limit) in [
        ("destination", PATH_LIMIT),
        ("temporary_file", PATH_LIMIT),
        ("error", ERROR_LIMIT),
    ] {
        assert_eq!(record[field].as_str().expect("text").chars().count(), limit);
    }
    for field in [
        "destination_truncated",
        "temporary_file_truncated",
        "error_truncated",
    ] {
        assert_eq!(record[field], true);
    }
    let mut short = Vec::new();
    write_failure(
        &mut short,
        "create_parent",
        Path::new("file.json"),
        None,
        &error,
    )
    .expect("short record");
    let short: serde_json::Value = serde_json::from_slice(&short).expect("short JSON");
    assert_eq!(short["temporary_file"], serde_json::Value::Null);
    assert_eq!(short["destination_truncated"], false);
    assert_eq!(short["temporary_file_truncated"], false);
}

#[test]
fn broken_diagnostic_writer_does_not_mutate_native_error() {
    struct Broken;
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::BrokenPipe))
        }
        fn flush(&mut self) -> io::Result<()> {
            unreachable!("diagnostics must not flush")
        }
    }
    let original = io::Error::from_raw_os_error(5);
    let kind = original.kind();
    assert_eq!(
        write_failure(
            &mut Broken,
            "replace",
            Path::new("file.json"),
            None,
            &original
        )
        .expect_err("broken writer")
        .kind(),
        io::ErrorKind::BrokenPipe
    );
    assert_eq!(original.raw_os_error(), Some(5));
    assert_eq!(original.kind(), kind);
}

fn probe(case: &str) {
    let root = PathBuf::from(std::env::var_os("TOY_SESSION_TRACE_PROBE_ROOT").expect("root"));
    let destination = root.join("session.json");
    std::fs::write(&destination, "old checkpoint").expect("old checkpoint");
    let (actual, expected) = match case {
        "create_parent" => {
            let blocked = root.join("blocked");
            std::fs::write(&blocked, "not a directory").expect("blocked parent");
            let expected = std::fs::create_dir_all(&blocked).expect_err("native parent probe");
            let actual = super::super::write_state_file(&blocked.join("session.json"), BODY);
            assert_eq!(
                std::fs::read_to_string(blocked).expect("parent unchanged"),
                "not a directory"
            );
            (actual, expected)
        }
        "write_temp" => {
            let sequence = super::super::SESSION_COUNTER.load(Ordering::Relaxed);
            let temp = root.join(format!(".session.{}.{sequence}.tmp", std::process::id()));
            std::fs::create_dir(&temp).expect("block temp write");
            let expected = std::fs::write(&temp, BODY).expect_err("native write probe");
            (super::super::write_state_file(&destination, BODY), expected)
        }
        "replace" => {
            let temp = root.join("missing.tmp");
            let expected = std::fs::rename(&temp, &destination).expect_err("native rename probe");
            (
                super::super::replace_session_file(&temp, &destination),
                expected,
            )
        }
        "success" => {
            super::super::write_state_file(&destination, BODY).expect("successful save");
            assert_eq!(std::fs::read_to_string(destination).expect("saved"), BODY);
            return;
        }
        _ => panic!("unexpected probe case"),
    };
    let crate::session::SessionError::Io(actual) = actual.expect_err("save must fail") else {
        panic!("native I/O error variant must be preserved");
    };
    assert_eq!(actual.kind(), expected.kind());
    assert_eq!(actual.raw_os_error(), expected.raw_os_error());
    assert_eq!(
        std::fs::read_to_string(destination).expect("old checkpoint readable"),
        "old checkpoint"
    );
}

fn spawn_probe(case: &str, enabled: bool, broken_stderr: bool) -> (PathBuf, Output, u32) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("probe runtime")
        .block_on(spawn_probe_async(case, enabled, broken_stderr))
}

async fn spawn_probe_async(
    case: &str,
    enabled: bool,
    broken_stderr: bool,
) -> (PathBuf, Output, u32) {
    let sequence = super::super::SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "toy-session-trace-{}-{sequence}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir(&root).expect("exclusive probe root");
    let stderr = if broken_stderr {
        let sink = root.join("stderr-sink");
        std::fs::write(&sink, "read-only diagnostic handle").expect("sink");
        Stdio::from(std::fs::File::open(sink).expect("read-only stderr"))
    } else {
        Stdio::piped()
    };
    let child = Command::new(std::env::current_exe().expect("test executable"))
        .args(["--exact", TEST, "--nocapture"])
        .env("TOY_SESSION_TRACE_PROBE", case)
        .env("TOY_SESSION_TRACE_PROBE_ROOT", &root)
        .env("TOY_SESSION_TRACE", if enabled { "1" } else { "0" })
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(stderr)
        .kill_on_drop(true)
        .spawn()
        .expect("isolated probe");
    let (output, pid) = collect_probe(child, &root, case).await;
    (root, output, pid)
}

async fn drain(mut pipe: Option<impl AsyncRead + Unpin>) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if let Some(pipe) = &mut pipe {
        pipe.read_to_end(&mut bytes).await?;
    }
    Ok(bytes)
}

async fn collect_probe(mut child: tokio::process::Child, root: &Path, case: &str) -> (Output, u32) {
    let pid = child.id().expect("child pid");
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::try_join!(
            drain(child.stdout.take()),
            drain(child.stderr.take()),
            child.wait()
        )
    })
    .await;
    match result {
        Ok(Ok((stdout, stderr, status))) => (
            Output {
                status,
                stdout,
                stderr,
            },
            pid,
        ),
        failure => {
            child.kill().await.expect("kill and reap failed probe");
            panic!(
                "trace probe failed/deadline: {case}, root={}, {failure:?}",
                root.display()
            );
        }
    }
}

fn verify_probe(case: &str, enabled: bool, broken_stderr: bool) {
    let (root, output, pid) = spawn_probe(case, enabled, broken_stderr);
    assert!(
        output.status.success(),
        "{case}, root={}, {output:?}",
        root.display()
    );
    let stdout = String::from_utf8(output.stdout).expect("stdout UTF8");
    assert!(stdout.contains("1 passed; 0 failed; 0 ignored"), "{stdout}");
    assert!(
        !stdout.contains("session_io_failure"),
        "trace must not use stdout"
    );
    let stderr = String::from_utf8(output.stderr).expect("stderr UTF8");
    assert!(!stderr.contains(BODY), "session data must not be logged");
    let records = stderr
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("JSON stderr record"))
        .collect::<Vec<_>>();
    let expected = if enabled && !broken_stderr && case != "success" {
        if case == "replace" {
            vec!["replace", "cleanup_temp"]
        } else {
            vec![case]
        }
    } else {
        vec![]
    };
    assert_eq!(
        records
            .iter()
            .map(|record| record["stage"].as_str().expect("stage"))
            .collect::<Vec<_>>(),
        expected
    );
    for record in records {
        assert_eq!(record["type"], "session_io_failure");
        assert_eq!(record["pid"], pid);
        assert_eq!(record["destination_truncated"], false);
        assert_eq!(record["temporary_file_truncated"], false);
        assert_eq!(record["error_truncated"], false);
        assert!(record["os_code"].as_i64().is_some());
        let destination = if case == "create_parent" {
            root.join("blocked").join("session.json")
        } else {
            root.join("session.json")
        };
        assert_eq!(
            record["destination"],
            destination.to_string_lossy().as_ref()
        );
        assert_eq!(record["temporary_file"].is_null(), case == "create_parent");
    }
    if broken_stderr {
        assert_eq!(
            std::fs::read_to_string(root.join("stderr-sink")).expect("sink unchanged"),
            "read-only diagnostic handle"
        );
    }
    std::fs::remove_dir_all(&root).expect("cleanup verified probe");
}

#[test]
fn real_save_failure_keeps_native_error_and_optional_stderr() {
    if let Ok(case) = std::env::var("TOY_SESSION_TRACE_PROBE") {
        probe(&case);
        return;
    }
    let keys = [
        "TOY_SESSION_TRACE",
        "TOY_SESSION_TRACE_PROBE",
        "TOY_SESSION_TRACE_PROBE_ROOT",
    ];
    let original = keys.map(std::env::var_os);
    for case in ["create_parent", "write_temp", "replace", "success"] {
        for enabled in [false, true] {
            verify_probe(case, enabled, false);
        }
    }
    verify_probe("replace", true, true);
    assert_eq!(
        keys.map(std::env::var_os),
        original,
        "parent environment unchanged"
    );
}
