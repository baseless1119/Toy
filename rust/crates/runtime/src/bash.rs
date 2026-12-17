use std::env;
use std::io;
#[cfg(windows)]
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// 与回传给模型的截断帽（约 24k 字符）对齐：超过此体积就落盘，
// 保证被截断的输出总能通过 raw_output_path 回查完整内容。
const LARGE_OUTPUT_BYTES: usize = 24 * 1024;
// 单个管道保留在内存中的最大字节数，避免失控命令吐出海量日志把进程打 OOM；
// 超出部分仍持续排空并写入磁盘日志，避免子进程阻塞。
const MAX_IN_MEMORY_PIPE_BYTES: usize = 16 * 1024 * 1024;
const PIPE_LOG_BUFFER_BYTES: usize = 64 * 1024;
const MAX_RETAINED_LARGE_OUTPUT_FILES: usize = 40;

use tokio::io::AsyncReadExt;

use serde::{Deserialize, Serialize};
use tokio::process::Command as TokioCommand;
use tokio::runtime::Builder;
#[cfg(windows)]
use tokio::time::timeout;

use crate::conversation::RunContext;
use crate::process_trace::ProcessTrace;
use crate::sandbox::{
    build_linux_sandbox_command, resolve_sandbox_status_for_request, FilesystemIsolationMode,
    SandboxConfig, SandboxStatus,
};
use crate::tool_process::ToolProcess;
use crate::ConfigLoader;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BashCommandInput {
    pub command: String,
    pub timeout: Option<u64>,
    pub description: Option<String>,
    #[serde(rename = "run_in_background")]
    pub run_in_background: Option<bool>,
    #[serde(rename = "dangerouslyDisableSandbox")]
    pub dangerously_disable_sandbox: Option<bool>,
    #[serde(rename = "namespaceRestrictions")]
    pub namespace_restrictions: Option<bool>,
    #[serde(rename = "isolateNetwork")]
    pub isolate_network: Option<bool>,
    #[serde(rename = "filesystemMode")]
    pub filesystem_mode: Option<FilesystemIsolationMode>,
    #[serde(rename = "allowedMounts")]
    pub allowed_mounts: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BashCommandOutput {
    pub stdout: String,
    pub stderr: String,
    #[serde(rename = "exitCode")]
    pub exit_code: Option<i32>,
    #[serde(rename = "rawOutputPath")]
    pub raw_output_path: Option<String>,
    pub interrupted: bool,
    #[serde(rename = "isImage")]
    pub is_image: Option<bool>,
    #[serde(rename = "backgroundTaskId")]
    pub background_task_id: Option<String>,
    #[serde(rename = "backgroundedByUser")]
    pub backgrounded_by_user: Option<bool>,
    #[serde(rename = "assistantAutoBackgrounded")]
    pub assistant_auto_backgrounded: Option<bool>,
    #[serde(rename = "dangerouslyDisableSandbox")]
    pub dangerously_disable_sandbox: Option<bool>,
    #[serde(rename = "returnCodeInterpretation")]
    pub return_code_interpretation: Option<String>,
    #[serde(rename = "noOutputExpected")]
    pub no_output_expected: Option<bool>,
    #[serde(rename = "structuredContent")]
    pub structured_content: Option<Vec<serde_json::Value>>,
    #[serde(rename = "persistedOutputPath")]
    pub persisted_output_path: Option<String>,
    #[serde(rename = "persistedOutputSize")]
    pub persisted_output_size: Option<u64>,
    #[serde(rename = "sandboxStatus")]
    pub sandbox_status: Option<SandboxStatus>,
}

pub fn execute_bash_with_context(
    input: BashCommandInput,
    context: &RunContext,
) -> io::Result<BashCommandOutput> {
    let trace = ProcessTrace::new();
    trace.record("run_begin", None);
    if context.is_cancelled() {
        trace.record("cancelled_before_spawn", None);
        return Ok(context_interrupted_output(context.is_timed_out(), None));
    }
    let cwd = context.cwd().to_path_buf();
    trace.record("sandbox_begin", None);
    let sandbox_status = sandbox_status_for_input(&input, &cwd);
    trace.record("sandbox_done", None);
    // Keep a dedicated current-thread runtime per foreground bash invocation so
    // blocking stdio pipe reads are isolated and traced during shutdown.
    let runtime = Builder::new_current_thread().enable_all().build()?;
    trace.record("runtime_ready", None);
    let result = runtime.block_on(execute_bash_async_with_context(
        input,
        sandbox_status,
        cwd,
        context,
        &trace,
    ));
    trace.record(
        if result.is_ok() {
            "run_future_done"
        } else {
            "run_future_error"
        },
        None,
    );
    trace.record("runtime_drop_begin", None);
    runtime.shutdown_timeout(Duration::from_secs(1));
    trace.record("runtime_drop_done", None);
    result
}

pub fn execute_bash(input: BashCommandInput) -> io::Result<BashCommandOutput> {
    let cwd = env::current_dir()?;
    if !input.run_in_background.unwrap_or(false) {
        let timeout_ms = input.timeout.unwrap_or(300_000);
        let mut output =
            execute_bash_with_context(input, &RunContext::new("shell", "foreground", cwd))?;
        if output.return_code_interpretation.as_deref() == Some("timeout") {
            output.stderr = format!("Command exceeded timeout of {timeout_ms} ms");
        }
        return Ok(output);
    }
    let sandbox_status = sandbox_status_for_input(&input, &cwd);
    {
        let mut child = prepare_command(&input.command, &cwd, &sandbox_status, false);
        let child = child
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        Ok(BashCommandOutput {
            stdout: String::new(),
            stderr: String::new(),
            exit_code: None,
            raw_output_path: None,
            interrupted: false,
            is_image: None,
            background_task_id: Some(child.id().to_string()),
            backgrounded_by_user: Some(false),
            assistant_auto_backgrounded: Some(false),
            dangerously_disable_sandbox: input.dangerously_disable_sandbox,
            return_code_interpretation: None,
            no_output_expected: Some(true),
            structured_content: None,
            persisted_output_path: None,
            persisted_output_size: None,
            sandbox_status: Some(sandbox_status),
        })
    }
}

#[allow(clippy::too_many_lines)]
async fn execute_bash_async_with_context(
    input: BashCommandInput,
    sandbox_status: SandboxStatus,
    cwd: std::path::PathBuf,
    context: &RunContext,
    trace: &ProcessTrace,
) -> io::Result<BashCommandOutput> {
    // Foreground agent commands must eventually return control to the model.
    let deadline = input
        .timeout
        .or(Some(300_000))
        .map(|ms| {
            Instant::now()
                .checked_add(Duration::from_millis(ms))
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "bash timeout out of range")
                })
        })
        .transpose()?;
    trace.record("shell_prepare_begin", None);
    let mut command = prepare_tokio_command(&input.command, &cwd, &sandbox_status, true);
    trace.record("shell_prepare_done", None);
    // Shell descendants inherit this group, allowing cancellation to close all
    // inherited stdout/stderr pipes rather than waiting for orphaned children.
    #[cfg(unix)]
    command.process_group(0);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    trace.record("spawn_begin", None);
    let mut child = ToolProcess::spawn(command)?;
    let process_id = child.id();
    trace.record("spawn_done", process_id);
    let stdout = child
        .stdout()
        .ok_or_else(|| io::Error::other("failed to capture command stdout"))?;
    let stderr = child
        .stderr()
        .ok_or_else(|| io::Error::other("failed to capture command stderr"))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let prefix = cwd
        .join(".toy/task-logs")
        .join(format!("bash-{}-{stamp}", process_id.unwrap_or(0)));
    let journal = crate::task_journal::TaskJournal::open(
        prefix.with_extension("jsonl"),
        input.timeout.unwrap_or(300_000).div_ceil(1000),
        serde_json::json!({"session":context.session_id(),"run":context.run_id(),"pid":process_id,"command":input.command}),
    );
    let stdout_task = tokio::spawn(read_command_pipe(stdout, prefix.with_extension("stdout")));
    let stderr_task = tokio::spawn(read_command_pipe(stderr, prefix.with_extension("stderr")));
    let mut exited = false;
    let mut exit_code = None;
    let mut timed_out;
    let cancelled = loop {
        timed_out =
            context.is_timed_out() || deadline.is_some_and(|deadline| Instant::now() >= deadline);
        if context.is_cancelled() || timed_out {
            break true;
        }
        if !exited {
            if let Some(status) = child.try_wait()? {
                exited = true;
                exit_code = exit_code_from_status(status);
            }
        }
        // Keep observing cancellation even if the shell has exited while a
        // descendant still owns an inherited output pipe.
        if exited && stdout_task.is_finished() && stderr_task.is_finished() {
            break false;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    if cancelled {
        journal.record(serde_json::json!({"stage":"stopping","timeout":timed_out}));
        trace.record("cancel_observed", process_id);
        terminate_and_finish_readers(child, process_id, stdout_task, stderr_task, trace).await?;
        journal.record(serde_json::json!({"stage":"stopped"}));
        return Ok(context_interrupted_output(timed_out, Some(sandbox_status)));
    }
    trace.record("reader_join_begin", process_id);
    let stdout = stdout_task.await.map_err(io::Error::other)??;
    let stderr = stderr_task.await.map_err(io::Error::other)??;
    trace.record("reader_join_done", process_id);
    journal.record(serde_json::json!({"stage":"finished","exit_code":exit_code,"stdout_bytes":stdout.len(),"stderr_bytes":stderr.len()}));
    #[cfg(windows)]
    trace.record("job_close_begin", process_id);
    drop(child);
    #[cfg(windows)]
    trace.record("job_close_done", process_id);
    let stdout = String::from_utf8_lossy(&stdout).into_owned();
    let stderr = String::from_utf8_lossy(&stderr).into_owned();
    let raw_output_path = persist_large_output(&cwd, &stdout, &stderr)?;
    let no_output_expected = Some(stdout.is_empty() && stderr.is_empty());
    Ok(BashCommandOutput {
        stdout,
        stderr,
        exit_code,
        raw_output_path,
        interrupted: false,
        is_image: None,
        background_task_id: None,
        backgrounded_by_user: None,
        assistant_auto_backgrounded: None,
        dangerously_disable_sandbox: input.dangerously_disable_sandbox,
        return_code_interpretation: exit_code
            .filter(|code| *code != 0)
            .map(|code| format!("exit_code:{code}")),
        no_output_expected,
        structured_content: None,
        persisted_output_path: None,
        persisted_output_size: None,
        sandbox_status: Some(sandbox_status),
    })
}

fn exit_code_from_status(status: std::process::ExitStatus) -> Option<i32> {
    if let Some(code) = status.code() {
        return Some(code);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.signal().map(|signal| 128 + signal)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

async fn read_command_pipe(
    pipe: impl tokio::io::AsyncRead + Unpin,
    path: std::path::PathBuf,
) -> io::Result<Vec<u8>> {
    read_command_pipe_with_limit(pipe, path, MAX_IN_MEMORY_PIPE_BYTES).await
}

async fn read_command_pipe_with_limit(
    mut pipe: impl tokio::io::AsyncRead + Unpin,
    path: std::path::PathBuf,
    max_in_memory_bytes: usize,
) -> io::Result<Vec<u8>> {
    use tokio::io::{AsyncWriteExt, BufWriter};
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut output: Option<BufWriter<tokio::fs::File>> = None;
    let mut failed = false;
    let mut dropped_from_memory = 0usize;
    loop {
        let count = pipe.read(&mut chunk).await?;
        if count == 0 {
            break;
        }
        let remaining = max_in_memory_bytes.saturating_sub(bytes.len());
        if remaining > 0 {
            bytes.extend_from_slice(&chunk[..count.min(remaining)]);
        }
        if count > remaining {
            dropped_from_memory = dropped_from_memory.saturating_add(count - remaining);
        }
        if !failed {
            let write = async {
                if output.is_none() {
                    if let Some(parent) = path.parent() {
                        tokio::fs::create_dir_all(parent).await?;
                    }
                    let file = tokio::fs::OpenOptions::new()
                        .create_new(true)
                        .write(true)
                        .open(&path)
                        .await?;
                    output = Some(BufWriter::with_capacity(PIPE_LOG_BUFFER_BYTES, file));
                }
                if let Some(writer) = output.as_mut() {
                    writer.write_all(&chunk[..count]).await?;
                }
                Ok::<(), io::Error>(())
            }
            .await;
            if let Err(error) = write {
                eprintln!("command journal {}: {error}", path.display());
                failed = true;
            }
        }
    }
    if let Some(mut writer) = output {
        let _ = writer.flush().await;
    }
    if dropped_from_memory > 0 {
        let notice = format!(
            "\n... [truncated {dropped_from_memory} bytes in memory; full stream in {}] ...",
            path.display()
        );
        bytes.extend_from_slice(notice.as_bytes());
    }
    Ok(bytes)
}

async fn terminate_and_finish_readers(
    child: ToolProcess,
    process_id: Option<u32>,
    stdout_task: tokio::task::JoinHandle<io::Result<Vec<u8>>>,
    stderr_task: tokio::task::JoinHandle<io::Result<Vec<u8>>>,
    trace: &ProcessTrace,
) -> io::Result<()> {
    let cleanup = child.terminate(process_id, trace).await;
    #[cfg(windows)]
    {
        cleanup?;
        // External pipe owners can outlive the Windows job (for example WSL).
        trace.record("reader_join_begin", process_id);
        let readers = async {
            stdout_task.await.map_err(io::Error::other)??;
            stderr_task.await.map_err(io::Error::other)??;
            Ok::<(), io::Error>(())
        };
        if let Ok(result) = timeout(Duration::from_secs(1), readers).await {
            result?;
        }
        trace.record("reader_join_done", process_id);
    }
    #[cfg(not(windows))]
    {
        cleanup?;
        trace.record("reader_abort_begin", process_id);
        stdout_task.abort();
        stderr_task.abort();
        trace.record("reader_abort_done", process_id);
    }
    Ok(())
}

fn context_interrupted_output(
    timed_out: bool,
    sandbox: Option<SandboxStatus>,
) -> BashCommandOutput {
    let mut output = interrupted_output(
        if timed_out {
            "Command timed out"
        } else {
            "Command cancelled"
        },
        sandbox,
    );
    if timed_out {
        output.return_code_interpretation = Some("timeout".into());
    }
    output
}

fn persist_large_output(
    cwd: &std::path::Path,
    stdout: &str,
    stderr: &str,
) -> io::Result<Option<String>> {
    if stdout.len().saturating_add(stderr.len()) <= LARGE_OUTPUT_BYTES {
        return Ok(None);
    }
    let directory = cwd.join(".toy").join("tool-output");
    std::fs::create_dir_all(&directory)?;
    crate::task_journal::prune_old_files(&directory, MAX_RETAINED_LARGE_OUTPUT_FILES);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = directory.join(format!("bash-{}-{timestamp}.log", std::process::id()));
    let content = format!("[stdout]\n{stdout}\n\n[stderr]\n{stderr}\n");
    std::fs::write(&path, content)?;
    Ok(Some(path.display().to_string()))
}

fn interrupted_output(message: &str, sandbox_status: Option<SandboxStatus>) -> BashCommandOutput {
    BashCommandOutput {
        stdout: String::new(),
        stderr: message.to_string(),
        exit_code: None,
        raw_output_path: None,
        interrupted: true,
        is_image: None,
        background_task_id: None,
        backgrounded_by_user: None,
        assistant_auto_backgrounded: None,
        dangerously_disable_sandbox: None,
        return_code_interpretation: Some(String::from("cancelled")),
        no_output_expected: Some(true),
        structured_content: None,
        persisted_output_path: None,
        persisted_output_size: None,
        sandbox_status,
    }
}

fn sandbox_status_for_input(input: &BashCommandInput, cwd: &std::path::Path) -> SandboxStatus {
    let config = ConfigLoader::default_for(cwd).load().map_or_else(
        |_| SandboxConfig::default(),
        |runtime_config| runtime_config.sandbox().clone(),
    );
    let request = config.resolve_request(
        input.dangerously_disable_sandbox.map(|disabled| !disabled),
        input.namespace_restrictions,
        input.isolate_network,
        input.filesystem_mode,
        input.allowed_mounts.clone(),
    );
    resolve_sandbox_status_for_request(&request, cwd)
}

fn prepare_command(
    command: &str,
    cwd: &std::path::Path,
    sandbox_status: &SandboxStatus,
    create_dirs: bool,
) -> Command {
    if create_dirs && sandbox_status.filesystem_active {
        prepare_sandbox_dirs(cwd);
    }

    if let Some(launcher) = build_linux_sandbox_command(command, cwd, sandbox_status) {
        let mut prepared = Command::new(launcher.program);
        prepared.args(launcher.args);
        prepared.current_dir(cwd);
        prepared.envs(launcher.env);
        return prepared;
    }

    let (program, args) = shell_invocation(command);
    let mut prepared = Command::new(program);
    prepared.args(args).current_dir(cwd);
    crate::hide_console_window(&mut prepared);
    if sandbox_status.filesystem_active {
        prepared.env("HOME", cwd.join(".sandbox-home"));
        prepared.env("TMPDIR", cwd.join(".sandbox-tmp"));
    }
    prepared
}

fn prepare_tokio_command(
    command: &str,
    cwd: &std::path::Path,
    sandbox_status: &SandboxStatus,
    create_dirs: bool,
) -> TokioCommand {
    if create_dirs && sandbox_status.filesystem_active {
        prepare_sandbox_dirs(cwd);
    }

    if let Some(launcher) = build_linux_sandbox_command(command, cwd, sandbox_status) {
        let mut prepared = TokioCommand::new(launcher.program);
        prepared.args(launcher.args);
        prepared.current_dir(cwd);
        prepared.envs(launcher.env);
        return prepared;
    }

    let (program, args) = shell_invocation(command);
    let mut prepared = TokioCommand::new(program);
    prepared.args(args).current_dir(cwd);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        prepared.creation_flags(CREATE_NO_WINDOW);
    }
    if sandbox_status.filesystem_active {
        prepared.env("HOME", cwd.join(".sandbox-home"));
        prepared.env("TMPDIR", cwd.join(".sandbox-tmp"));
    }
    prepared
}

fn shell_invocation(command: &str) -> (String, Vec<String>) {
    #[cfg(windows)]
    if let Some(shell) = find_unix_shell() {
        return (shell, vec!["-lc".to_string(), command.to_string()]);
    }
    #[cfg(windows)]
    {
        (
            "powershell.exe".to_string(),
            vec![
                "-NoProfile".to_string(),
                "-NonInteractive".to_string(),
                "-Command".to_string(),
                command.to_string(),
            ],
        )
    }
    #[cfg(not(windows))]
    {
        (
            "sh".to_string(),
            vec!["-lc".to_string(), command.to_string()],
        )
    }
}

#[cfg(windows)]
fn find_unix_shell() -> Option<String> {
    static CACHED: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    CACHED
        .get_or_init(|| {
            if let Some(paths) = env::var_os("PATH") {
                for dir in env::split_paths(&paths) {
                    let candidate = dir.join("sh.exe");
                    if candidate.is_file() {
                        return Some(candidate.display().to_string());
                    }
                }
            }

            let mut candidates = vec![
                PathBuf::from(r"C:\Program Files\Git\bin\sh.exe"),
                PathBuf::from(r"C:\Program Files\Git\usr\bin\sh.exe"),
                PathBuf::from(r"C:\Program Files (x86)\Git\bin\sh.exe"),
            ];
            if let Some(local_app_data) = env::var_os("LOCALAPPDATA") {
                let local_app_data = PathBuf::from(local_app_data);
                candidates.push(
                    local_app_data
                        .join("Programs")
                        .join("Git")
                        .join("bin")
                        .join("sh.exe"),
                );
                candidates.extend(ugit_bundled_shells(&local_app_data.join("UGit")));
            }

            candidates
                .into_iter()
                .find(|candidate| candidate.is_file())
                .map(|candidate| candidate.display().to_string())
        })
        .clone()
}

#[cfg(windows)]
fn ugit_bundled_shells(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut versions: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("app-"))
        .map(|entry| entry.path())
        .collect();
    versions.sort();
    versions
        .into_iter()
        .rev()
        .flat_map(|version| {
            ["bin", "usr/bin"].map(|dir| {
                version
                    .join("resources")
                    .join("app")
                    .join("git")
                    .join(dir)
                    .join("sh.exe")
            })
        })
        .collect()
}

fn prepare_sandbox_dirs(cwd: &std::path::Path) {
    let _ = std::fs::create_dir_all(cwd.join(".sandbox-home"));
    let _ = std::fs::create_dir_all(cwd.join(".sandbox-tmp"));
}

#[cfg(all(test, windows))]
#[path = "bash/windows_tests.rs"]
mod windows_tests;

#[cfg(test)]
mod tests {
    use super::{execute_bash, BashCommandInput};
    use crate::sandbox::FilesystemIsolationMode;

    #[test]
    fn context_exit_interpretation_matches_nonzero_status() {
        let _guard = crate::test_env_lock();
        let context = crate::RunContext::new("test", "exit-status", std::env::temp_dir());
        for code in [0, 1, 7] {
            let input = serde_json::from_value(serde_json::json!({
                "command": format!("exit {code}"), "timeout": 30000,
                "dangerouslyDisableSandbox": true,
            }))
            .expect("bash input");
            let output = super::execute_bash_with_context(input, &context).expect("exit output");
            assert_eq!(output.exit_code, Some(code));
            assert_eq!(
                output.return_code_interpretation,
                (code != 0).then(|| format!("exit_code:{code}"))
            );
            assert!(!output.interrupted);
        }
    }

    #[test]
    fn context_deadline_is_a_timeout_not_user_cancellation() {
        let _guard = crate::test_env_lock();
        let command = if cfg!(windows) {
            "powershell.exe -NoProfile -NonInteractive -Command 'Start-Sleep -Seconds 30'"
        } else {
            "sleep 30 &"
        };
        let input = serde_json::from_value(serde_json::json!({
            "command": command, "timeout": 30000, "dangerouslyDisableSandbox": true,
        }))
        .expect("bash input");
        let context = crate::RunContext::new("test", "deadline", std::env::temp_dir())
            .with_timeout(std::time::Duration::from_millis(100));
        let started = std::time::Instant::now();
        let output = super::execute_bash_with_context(input, &context).expect("deadline output");
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        let result = crate::ToolResult::from_bash(output, 0);
        assert!(result.is_error);
        assert!(result.timed_out);
        assert!(!result.cancelled);
    }

    #[test]
    fn executes_simple_command() {
        let _guard = crate::test_env_lock();
        let output = execute_bash(BashCommandInput {
            command: String::from("printf 'hello'"),
            // This checks output, not launch latency on a loaded Windows host.
            timeout: Some(10_000),
            description: None,
            run_in_background: Some(false),
            dangerously_disable_sandbox: Some(false),
            namespace_restrictions: Some(false),
            isolate_network: Some(false),
            filesystem_mode: Some(FilesystemIsolationMode::WorkspaceOnly),
            allowed_mounts: None,
        })
        .expect("bash command should execute");

        assert!(!output.interrupted, "{output:?}");
        assert_eq!(output.stdout, "hello", "{output:?}");
        assert!(output.sandbox_status.is_some());
    }

    #[test]
    fn disables_sandbox_when_requested() {
        let _guard = crate::test_env_lock();
        let output = execute_bash(BashCommandInput {
            command: String::from("printf 'hello'"),
            timeout: Some(1_000),
            description: None,
            run_in_background: Some(false),
            dangerously_disable_sandbox: Some(true),
            namespace_restrictions: None,
            isolate_network: None,
            filesystem_mode: None,
            allowed_mounts: None,
        })
        .expect("bash command should execute");

        assert!(!output.sandbox_status.expect("sandbox status").enabled);
    }

    #[test]
    fn pipe_reader_caps_in_memory_bytes_and_spools_full_stream_to_disk() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let dir = std::env::temp_dir().join(format!(
            "toy-bash-pipe-cap-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let log_path = dir.join("pipe.stdout");
        let payload = vec![b'x'; 256];
        let captured = runtime
            .block_on(super::read_command_pipe_with_limit(
                payload.as_slice(),
                log_path.clone(),
                64,
            ))
            .expect("pipe read");
        let text = String::from_utf8(captured).expect("utf8");
        assert!(text.starts_with(&"x".repeat(64)));
        assert!(text.contains("truncated 192 bytes in memory"));
        let on_disk = std::fs::read(&log_path).expect("full disk spool");
        assert_eq!(on_disk.len(), 256);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn signal_terminated_process_reports_128_plus_signal() {
        let _guard = crate::test_env_lock();
        let output = execute_bash(BashCommandInput {
            command: String::from("kill -9 $$"),
            timeout: Some(5_000),
            description: None,
            run_in_background: Some(false),
            dangerously_disable_sandbox: Some(true),
            namespace_restrictions: None,
            isolate_network: None,
            filesystem_mode: None,
            allowed_mounts: None,
        })
        .expect("bash command should execute");

        assert_eq!(output.exit_code, Some(137), "{output:?}");
        assert_eq!(
            output.return_code_interpretation.as_deref(),
            Some("exit_code:137")
        );
    }
}
