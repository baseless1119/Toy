use std::io::{Read, Write};
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::process::Child;

const ADDRESS: &str = "TOY_TEST_NATIVE_SHELL_ADDRESS";
const EXECUTABLE: &str = "TOY_TEST_NATIVE_SHELL_EXECUTABLE";
const EXACT: &str = "bash::windows_tests::native_command_probe";
const LIMIT: usize = 64 * 1024;

#[test]
fn native_command_probe() {
    let Some(address) = std::env::var_os(ADDRESS) else {
        return;
    };
    let address: std::net::SocketAddr = address
        .to_str()
        .expect("probe address UTF-8")
        .parse()
        .expect("probe address");
    assert!(address.ip().is_loopback(), "test IPC must stay local");
    let deadline = Duration::from_secs(10);
    let mut socket =
        std::net::TcpStream::connect_timeout(&address, deadline).expect("connect probe");
    socket
        .set_read_timeout(Some(deadline))
        .expect("read deadline");
    socket
        .set_write_timeout(Some(deadline))
        .expect("write deadline");
    socket
        .write_all(&std::process::id().to_le_bytes())
        .expect("ready PID");
    let mut release = [0];
    socket.read_exact(&mut release).expect("explicit release");
    assert_eq!(release, [b'!']);
}

async fn handshake(
    child: &mut Child,
    listener: &TcpListener,
) -> std::io::Result<(ExitStatus, bool, u32)> {
    let (mut socket, _) = listener.accept().await?;
    let mut pid = [0; 4];
    socket.read_exact(&mut pid).await?;
    let root_alive = child.try_wait()?.is_none();
    socket.write_all(b"!").await?;
    socket.shutdown().await?;
    Ok((child.wait().await?, root_alive, u32::from_le_bytes(pid)))
}

async fn check_shell_root(directory: &std::path::Path) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind IPC");
    let command = if super::find_unix_shell().is_some() {
        format!("\"${EXECUTABLE}\" --exact {EXACT} --nocapture")
    } else {
        format!("& $env:{EXECUTABLE} --exact {EXACT} --nocapture")
    };
    let request = crate::sandbox::SandboxConfig::default().resolve_request(
        Some(false),
        None,
        None,
        None,
        None,
    );
    let status = crate::sandbox::resolve_sandbox_status_for_request(&request, directory);
    let home = directory.join("home");
    std::fs::create_dir(&home).expect("isolated HOME");
    let mut child = super::prepare_tokio_command(&command, directory, &status, false)
        .env(
            ADDRESS,
            listener.local_addr().expect("IPC address").to_string(),
        )
        .env(
            EXECUTABLE,
            std::env::current_exe().expect("test executable"),
        )
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("native command");
    let root_pid = child.id().expect("root PID");
    let read_limit = u64::try_from(LIMIT + 1).expect("bounded output length");
    let mut stdout = child.stdout.take().expect("stdout").take(read_limit);
    let mut stderr = child.stderr.take().expect("stderr").take(read_limit);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::try_join!(
            handshake(&mut child, &listener),
            stdout.read_to_end(&mut out),
            stderr.read_to_end(&mut err)
        )
    })
    .await;
    if !matches!(&result, Ok(Ok(_))) {
        let _ = child.start_kill();
        child.wait().await.expect("reap failed shell root");
    }
    std::fs::write(directory.join("stdout.log"), &out).expect("retain stdout");
    std::fs::write(directory.join("stderr.log"), &err).expect("retain stderr");
    assert!(
        out.len() <= LIMIT && err.len() <= LIMIT,
        "probe output limit"
    );
    let ((exit, root_alive, native_pid), _, _) = result
        .unwrap_or_else(|error| {
            panic!(
                "native ready/release deadline: {error}; root PID {root_pid}; fixture {}",
                directory.display()
            )
        })
        .unwrap_or_else(|error| {
            panic!(
                "native IPC/drain: {error}; root PID {root_pid}; fixture {}",
                directory.display()
            )
        });
    assert!(
        root_alive,
        "shell root exited before its foreground native command"
    );
    assert_ne!(
        native_pid, root_pid,
        "shell root was replaced by native command"
    );
    assert!(
        exit.success(),
        "native probe failed: {exit}; fixture {}",
        directory.display()
    );
    let text = String::from_utf8(out).expect("probe stdout UTF-8");
    assert!(
        text.contains(&format!("{EXACT} ... ok")),
        "wrong native probe: {text}"
    );
    assert!(
        text.contains("1 passed; 0 failed"),
        "native probe did not run exactly once: {text}"
    );
}

#[test]
fn shell_root_stays_alive_while_native_command_runs() {
    let _guard = crate::test_env_lock();
    let directory = std::env::temp_dir().join(format!(
        "toy-shell-root-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir(&directory).expect("new fixture directory");
    eprintln!(
        "shell-root fixture retained on failure: {}",
        directory.display()
    );
    let before = [
        std::env::var_os(ADDRESS),
        std::env::var_os(EXECUTABLE),
        std::env::var_os("HOME"),
        std::env::var_os("USERPROFILE"),
    ];
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(check_shell_root(&directory));
    assert!(
        before
            == [
                std::env::var_os(ADDRESS),
                std::env::var_os(EXECUTABLE),
                std::env::var_os("HOME"),
                std::env::var_os("USERPROFILE")
            ],
        "parent environment changed"
    );
    std::fs::remove_dir_all(directory).expect("remove successful fixture");
}
