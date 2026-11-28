//! Owned foreground-tool process scope. Windows children enter a job before running.
use std::io;
use std::process::ExitStatus;

use tokio::process::{ChildStderr, ChildStdout, Command};

use crate::process_trace::ProcessTrace;

pub(crate) struct ToolProcess {
    #[cfg(not(windows))]
    child: tokio::process::Child,
    #[cfg(windows)]
    child: Box<dyn process_wrap::tokio::ChildWrapper>,
}

impl ToolProcess {
    pub(crate) fn spawn(command: Command) -> io::Result<Self> {
        #[cfg(not(windows))]
        let child = {
            let mut command = command;
            command.spawn()?
        };
        #[cfg(windows)]
        let child = {
            // CommandWrap owns the command; the native child is never resumed
            // before assignment. There is deliberately no unwrapped fallback.
            spawn_job(command, |_| {}).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("Windows foreground job spawn/setup failed (no fallback): {error}"),
                )
            })?
        };
        Ok(Self { child })
    }

    pub(crate) fn id(&self) -> Option<u32> {
        self.child.id()
    }

    pub(crate) fn stdout(&mut self) -> Option<ChildStdout> {
        #[cfg(not(windows))]
        {
            self.child.stdout.take()
        }
        #[cfg(windows)]
        {
            self.child.stdout().take()
        }
    }

    pub(crate) fn stderr(&mut self) -> Option<ChildStderr> {
        #[cfg(not(windows))]
        {
            self.child.stderr.take()
        }
        #[cfg(windows)]
        {
            self.child.stderr().take()
        }
    }

    pub(crate) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        #[cfg(not(windows))]
        {
            self.child.try_wait()
        }
        // Our only child wrapper is JobObject. Inspect its native root without
        // consuming job completion notifications or asserting whole-job exit.
        #[cfg(windows)]
        {
            self.child.inner_mut().try_wait()
        }
    }

    // Consuming self closes the Windows job before returning, including on error.
    // Only native root status is awaited; callers still drain their pipe readers.
    pub(crate) async fn terminate(
        mut self,
        original_pid: Option<u32>,
        trace: &ProcessTrace,
    ) -> io::Result<()> {
        trace.record("tree_cleanup_begin", original_pid);
        #[cfg(unix)]
        if let Some(pid) = original_pid
            .and_then(|id| i32::try_from(id).ok())
            .and_then(rustix::process::Pid::from_raw)
        {
            trace.record("group_kill_begin", original_pid);
            let result = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
            trace.record(
                if result.is_ok() {
                    "group_kill_done"
                } else {
                    "group_kill_error"
                },
                original_pid,
            );
        }
        #[cfg(windows)]
        {
            trace.record("job_terminate_begin", original_pid);
            let result = self.child.start_kill();
            trace.record(
                if result.is_ok() {
                    "job_terminate_done"
                } else {
                    "job_terminate_error"
                },
                original_pid,
            );
            result?;
            trace.record("root_reap_begin", original_pid);
            let status = self.child.inner_mut().wait().await?;
            trace.record_exit("root_reap_done", original_pid, status.code());
            trace.record("job_close_begin", original_pid);
            drop(self);
            trace.record("job_close_done", original_pid);
        }
        #[cfg(not(windows))]
        {
            trace.record("root_kill_begin", original_pid);
            let killed = self.child.kill().await;
            trace.record(
                if killed.is_ok() {
                    "root_kill_done"
                } else {
                    "root_kill_error"
                },
                original_pid,
            );
            trace.record("root_reap_begin", original_pid);
            let reaped = self.child.wait().await;
            trace.record(
                if reaped.is_ok() {
                    "root_reap_done"
                } else {
                    "root_reap_error"
                },
                original_pid,
            );
        }
        trace.record("tree_cleanup_done", original_pid);
        Ok(())
    }
}

#[cfg(windows)]
fn spawn_job(
    command: Command,
    configure: impl FnOnce(&mut process_wrap::tokio::CommandWrap),
) -> io::Result<Box<dyn process_wrap::tokio::ChildWrapper>> {
    use process_wrap::tokio::{CommandWrap, CreationFlags, JobObject, KillOnDrop};
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;
    let mut wrapped = CommandWrap::from(command);
    wrapped
        .wrap(CreationFlags(CREATE_NO_WINDOW))
        .wrap(KillOnDrop);
    configure(&mut wrapped);
    wrapped.wrap(JobObject).spawn()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    use tokio::io::AsyncReadExt;

    const MODE: &str = "TOY_TEST_JOB_FIXTURE";
    const DIR: &str = "TOY_TEST_JOB_DIRECTORY";
    const SOCKET: &str = "TOY_TEST_JOB_SOCKET";
    const FIXTURE: &str = "tool_process::tests::native_process_fixture";

    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let path = std::env::temp_dir().join(format!(
                "toy-job-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("clock")
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).expect("fixture directory");
            Self(path)
        }
        fn command(&self, mode: &str) -> Command {
            let mut command = Command::new(std::env::current_exe().expect("test executable"));
            command
                .args(["--exact", FIXTURE, "--nocapture"])
                .env(MODE, mode)
                .env(DIR, &self.0)
                .env_remove(SOCKET)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            command
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn native_process_fixture() {
        let Ok(mode) = std::env::var(MODE) else {
            return;
        };
        let directory = PathBuf::from(std::env::var_os(DIR).expect("fixture directory"));
        if mode == "leaf" {
            // A quiet descendant has no output pipes. Keep its own loopback
            // socket alive so the parent can positively observe process exit.
            let _connection = std::env::var(SOCKET).ok().map(|address| {
                std::net::TcpStream::connect(address).expect("local liveness connection")
            });
            std::fs::write(directory.join("ready"), b"ready").expect("ready");
            std::thread::sleep(Duration::from_millis(1500));
            std::fs::write(directory.join("late"), b"unexpected descendant effect").expect("late");
        } else if mode == "record" {
            std::fs::write(directory.join("started"), b"must not run").expect("started");
        } else {
            assert!(mode == "orphan" || mode == "quiet" || mode == "relay");
            let mut command =
                std::process::Command::new(std::env::current_exe().expect("fixture executable"));
            command
                .args(["--exact", FIXTURE, "--nocapture"])
                .env(MODE, if mode == "relay" { "leaf" } else { "relay" })
                .stdin(Stdio::null());
            if mode == "quiet" {
                command.stdout(Stdio::null()).stderr(Stdio::null());
            }
            // Deliberately let the root exit without waiting. Job membership is
            // inherited by this native child; no shell or developer path involved.
            #[allow(clippy::zombie_processes)] // Deliberate orphan; Windows job owns cleanup.
            let _child = command.spawn().expect("native descendant");
        }
    }

    async fn root_exited_and_leaf_ready(child: &mut ToolProcess, directory: &Directory) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if child.try_wait().expect("root status").is_some()
                && directory.0.join("ready").exists()
            {
                return;
            }
            assert!(Instant::now() < deadline, "root exit and descendant ready");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
    }

    #[test]
    fn job_terminates_inherited_pipes_after_root_was_reaped() {
        let directory = Directory::new();
        runtime().block_on(async {
            let mut child = ToolProcess::spawn(directory.command("orphan")).expect("job spawn");
            let mut stdout = child.stdout().expect("stdout");
            let mut stderr = child.stderr().expect("stderr");
            let out = tokio::spawn(async move {
                let mut bytes = Vec::new();
                stdout.read_to_end(&mut bytes).await
            });
            let err = tokio::spawn(async move {
                let mut bytes = Vec::new();
                stderr.read_to_end(&mut bytes).await
            });
            root_exited_and_leaf_ready(&mut child, &directory).await;
            assert!(
                !out.is_finished() && !err.is_finished(),
                "orphan must really hold both pipes"
            );
            let trace = ProcessTrace::new();
            let pid = child.id();
            tokio::time::timeout(Duration::from_secs(2), child.terminate(pid, &trace))
                .await
                .expect("terminate promptly")
                .expect("terminate job");
            tokio::time::timeout(Duration::from_secs(2), async {
                out.await.expect("stdout task").expect("stdout EOF");
                err.await.expect("stderr task").expect("stderr EOF");
            })
            .await
            .expect("both pipes close");
            tokio::time::sleep(Duration::from_millis(1800)).await;
            assert!(
                !directory.0.join("late").exists(),
                "no delayed descendant side effects"
            );
        });
    }

    #[test]
    fn job_drop_kills_quiet_descendant_after_root_exit() {
        let directory = Directory::new();
        runtime().block_on(async {
            let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .expect("local listener");
            listener.set_nonblocking(true).expect("nonblocking accept");
            let mut command = directory.command("quiet");
            command.env(SOCKET, listener.local_addr().expect("address").to_string());
            let mut child = ToolProcess::spawn(command).expect("job spawn");
            root_exited_and_leaf_ready(&mut child, &directory).await;
            let (mut socket, _) = listener.accept().expect("ready grandchild connected");
            socket.set_nonblocking(true).expect("nonblocking probe");
            let alive = std::io::Read::read(&mut socket, &mut [0])
                .expect_err("grandchild still owns socket");
            assert_eq!(alive.kind(), io::ErrorKind::WouldBlock);
            drop(child);
            socket.set_nonblocking(false).expect("blocking EOF probe");
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("bounded EOF probe");
            match std::io::Read::read(&mut socket, &mut [0]) {
                Ok(0) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                    ) => {}
                other => panic!("grandchild socket must close on job drop: {other:?}"),
            }
            tokio::time::sleep(Duration::from_millis(1800)).await;
            assert!(
                !directory.0.join("late").exists(),
                "job close kills even descendants without pipes"
            );
        });
    }

    #[test]
    fn installation_error_never_resumes_or_falls_back() {
        use process_wrap::tokio::{ChildWrapper, CommandWrap, CommandWrapper};
        #[derive(Debug)]
        struct Reject;
        impl CommandWrapper for Reject {
            fn wrap_child(
                &mut self,
                _child: Box<dyn ChildWrapper>,
                _core: &CommandWrap,
            ) -> io::Result<Box<dyn ChildWrapper>> {
                Err(io::Error::other(
                    "injected pre-assignment installation failure",
                ))
            }
        }
        let directory = Directory::new();
        runtime().block_on(async {
            let result = spawn_job(directory.command("record"), |wrapped| {
                wrapped.wrap(Reject);
            });
            assert!(result.is_err());
            tokio::time::sleep(Duration::from_millis(250)).await;
            assert!(
                !directory.0.join("started").exists(),
                "suspended child must not execute on installation error"
            );
        });
    }
}
