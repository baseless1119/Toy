use std::ffi::OsStr;
use std::process::Command;

use serde_json::json;

use crate::config::{RuntimeFeatureConfig, RuntimeHookConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookEvent {
    PreToolUse,
    PostToolUse,
    UserPromptSubmit,
    SessionStart,
    SessionFork,
    Stop,
}

impl HookEvent {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PreToolUse => "PreToolUse",
            Self::PostToolUse => "PostToolUse",
            Self::UserPromptSubmit => "UserPromptSubmit",
            Self::SessionStart => "SessionStart",
            Self::SessionFork => "SessionFork",
            Self::Stop => "Stop",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRunResult {
    denied: bool,
    messages: Vec<String>,
}

impl HookRunResult {
    #[must_use]
    pub fn allow(messages: Vec<String>) -> Self {
        Self {
            denied: false,
            messages,
        }
    }

    #[must_use]
    pub fn is_denied(&self) -> bool {
        self.denied
    }

    #[must_use]
    pub fn messages(&self) -> &[String] {
        &self.messages
    }
}

const DEFAULT_HOOK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const MAX_HOOK_DIAGNOSTIC_BYTES: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRunner {
    config: RuntimeHookConfig,
    timeout: std::time::Duration,
}

impl Default for HookRunner {
    fn default() -> Self {
        Self {
            config: RuntimeHookConfig::default(),
            timeout: DEFAULT_HOOK_TIMEOUT,
        }
    }
}

impl HookRunner {
    #[must_use]
    pub fn new(config: RuntimeHookConfig) -> Self {
        Self {
            config,
            timeout: DEFAULT_HOOK_TIMEOUT,
        }
    }

    #[must_use]
    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.timeout = timeout;
        self
    }

    #[must_use]
    pub fn from_feature_config(feature_config: &RuntimeFeatureConfig) -> Self {
        Self::new(feature_config.hooks().clone())
    }

    #[must_use]
    pub fn run_pre_tool_use(&self, tool_name: &str, tool_input: &str) -> HookRunResult {
        self.run_commands(
            HookEvent::PreToolUse,
            self.config.pre_tool_use(),
            tool_name,
            tool_input,
            None,
            false,
        )
    }

    #[must_use]
    pub fn run_post_tool_use(
        &self,
        tool_name: &str,
        tool_input: &str,
        tool_output: &str,
        is_error: bool,
    ) -> HookRunResult {
        self.run_commands(
            HookEvent::PostToolUse,
            self.config.post_tool_use(),
            tool_name,
            tool_input,
            Some(tool_output),
            is_error,
        )
    }

    /// Runs `UserPromptSubmit` hooks before dispatching a user prompt (exit code 2 denies).
    #[must_use]
    pub fn run_user_prompt_submit(&self, prompt: &str) -> HookRunResult {
        self.run_lifecycle_commands(
            HookEvent::UserPromptSubmit,
            self.config.user_prompt_submit(),
            &json!({ "hook_event_name": HookEvent::UserPromptSubmit.as_str(), "prompt": prompt }),
            "prompt",
        )
    }

    /// Runs `SessionStart` hooks when a session is opened or created.
    #[must_use]
    pub fn run_session_start(&self, session_id: &str) -> HookRunResult {
        self.run_lifecycle_commands(
            HookEvent::SessionStart,
            self.config.session_start(),
            &json!({ "hook_event_name": HookEvent::SessionStart.as_str(), "session_id": session_id }),
            session_id,
        )
    }

    /// Runs `SessionFork` hooks when a session branch is forked.
    #[must_use]
    pub fn run_session_fork(&self, parent_id: &str, new_session_id: &str) -> HookRunResult {
        self.run_lifecycle_commands(
            HookEvent::SessionFork,
            self.config.session_fork(),
            &json!({
                "hook_event_name": HookEvent::SessionFork.as_str(),
                "parent_session_id": parent_id,
                "session_id": new_session_id,
            }),
            new_session_id,
        )
    }

    /// Runs `Stop` hooks after an agent turn finishes.
    #[must_use]
    pub fn run_stop(&self, stop_reason: &str) -> HookRunResult {
        self.run_lifecycle_commands(
            HookEvent::Stop,
            self.config.stop(),
            &json!({ "hook_event_name": HookEvent::Stop.as_str(), "stop_reason": stop_reason }),
            stop_reason,
        )
    }

    fn run_lifecycle_commands(
        &self,
        event: HookEvent,
        commands: &[String],
        payload: &serde_json::Value,
        target: &str,
    ) -> HookRunResult {
        if commands.is_empty() {
            return HookRunResult::allow(Vec::new());
        }
        let payload_str = payload.to_string();
        let mut messages = Vec::new();
        for command in commands {
            match self.run_command(
                command,
                event,
                target,
                &payload_str,
                None,
                false,
                &payload_str,
            ) {
                HookCommandOutcome::Allow { message } => {
                    if let Some(message) = message {
                        messages.push(message);
                    }
                }
                HookCommandOutcome::Deny { message } => {
                    messages.push(
                        message.unwrap_or_else(|| {
                            format!("{} hook denied `{target}`", event.as_str())
                        }),
                    );
                    return HookRunResult {
                        denied: true,
                        messages,
                    };
                }
                HookCommandOutcome::Warn { message } => messages.push(message),
            }
        }
        HookRunResult::allow(messages)
    }

    fn run_commands(
        &self,
        event: HookEvent,
        commands: &[String],
        tool_name: &str,
        tool_input: &str,
        tool_output: Option<&str>,
        is_error: bool,
    ) -> HookRunResult {
        if commands.is_empty() {
            return HookRunResult::allow(Vec::new());
        }

        let payload = json!({
            "hook_event_name": event.as_str(),
            "tool_name": tool_name,
            "tool_input": parse_tool_input(tool_input),
            "tool_input_json": tool_input,
            "tool_output": tool_output,
            "tool_result_is_error": is_error,
        })
        .to_string();

        let mut messages = Vec::new();

        for command in commands {
            match self.run_command(
                command,
                event,
                tool_name,
                tool_input,
                tool_output,
                is_error,
                &payload,
            ) {
                HookCommandOutcome::Allow { message } => {
                    if let Some(message) = message {
                        messages.push(message);
                    }
                }
                HookCommandOutcome::Deny { message } => {
                    let message = message.unwrap_or_else(|| {
                        format!("{} hook denied tool `{tool_name}`", event.as_str())
                    });
                    messages.push(message);
                    return HookRunResult {
                        denied: true,
                        messages,
                    };
                }
                HookCommandOutcome::Warn { message } => messages.push(message),
            }
        }

        HookRunResult::allow(messages)
    }

    #[allow(clippy::too_many_arguments, clippy::unused_self)]
    fn run_command(
        &self,
        command: &str,
        event: HookEvent,
        tool_name: &str,
        tool_input: &str,
        tool_output: Option<&str>,
        is_error: bool,
        payload: &str,
    ) -> HookCommandOutcome {
        let mut child = shell_command(command);
        child.stdin(std::process::Stdio::piped());
        child.stdout(std::process::Stdio::piped());
        child.stderr(std::process::Stdio::piped());
        child.env("HOOK_EVENT", event.as_str());
        child.env("HOOK_TOOL_NAME", tool_name);
        // Cap env-var copies to avoid OS env-size limits (32 KiB on Windows / E2BIG on Linux);
        // full JSON payload is always streamed over stdin.
        child.env("HOOK_TOOL_INPUT", bounded_env_slice(tool_input, 16 * 1024));
        child.env("HOOK_TOOL_IS_ERROR", if is_error { "1" } else { "0" });
        if let Some(tool_output) = tool_output {
            child.env(
                "HOOK_TOOL_OUTPUT",
                bounded_env_slice(tool_output, 16 * 1024),
            );
        }

        match child.output_with_stdin_timeout(payload.as_bytes(), self.timeout) {
            Ok(output) => {
                let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                let message = (!stdout.is_empty()).then_some(stdout);
                match output.status.code() {
                    Some(0) => HookCommandOutcome::Allow { message },
                    Some(2) => HookCommandOutcome::Deny { message },
                    Some(code) => HookCommandOutcome::Warn {
                        message: format_hook_warning(
                            command,
                            code,
                            message.as_deref(),
                            stderr.as_str(),
                        ),
                    },
                    None => HookCommandOutcome::Warn {
                        message: format!(
                            "{} hook `{command}` terminated by signal while handling `{tool_name}`",
                            event.as_str()
                        ),
                    },
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
                HookCommandOutcome::Warn {
                    message: format!(
                        "{} hook `{command}` timed out after {}ms for `{tool_name}` and was terminated",
                        event.as_str(),
                        self.timeout.as_millis()
                    ),
                }
            }
            Err(error) => HookCommandOutcome::Warn {
                message: format!(
                    "{} hook `{command}` failed to start for `{tool_name}`: {error}",
                    event.as_str()
                ),
            },
        }
    }
}

enum HookCommandOutcome {
    Allow { message: Option<String> },
    Deny { message: Option<String> },
    Warn { message: String },
}

fn bounded_env_slice(value: &str, max_bytes: usize) -> &str {
    if value.len() <= max_bytes {
        return value;
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

fn parse_tool_input(tool_input: &str) -> serde_json::Value {
    serde_json::from_str(tool_input).unwrap_or_else(|_| json!({ "raw": tool_input }))
}

fn format_hook_warning(command: &str, code: i32, stdout: Option<&str>, stderr: &str) -> String {
    let mut message =
        format!("Hook `{command}` exited with status {code}; allowing tool execution to continue");
    if let Some(stdout) = stdout.filter(|stdout| !stdout.is_empty()) {
        message.push_str(": ");
        message.push_str(bounded_env_slice(stdout, MAX_HOOK_DIAGNOSTIC_BYTES));
    } else if !stderr.is_empty() {
        message.push_str(": ");
        message.push_str(bounded_env_slice(stderr, MAX_HOOK_DIAGNOSTIC_BYTES));
    }
    message
}

fn shell_command(command: &str) -> CommandWithStdin {
    #[cfg(windows)]
    let command_builder = {
        let mut command_builder = Command::new("cmd");
        crate::hide_console_window(&mut command_builder);
        command_builder.arg("/C").arg(command);
        CommandWithStdin::new(command_builder)
    };

    #[cfg(not(windows))]
    let command_builder = {
        let mut command_builder = Command::new("sh");
        command_builder.arg("-lc").arg(command);
        CommandWithStdin::new(command_builder)
    };

    command_builder
}

struct CommandWithStdin {
    command: Command,
}

impl CommandWithStdin {
    fn new(command: Command) -> Self {
        Self { command }
    }

    fn stdin(&mut self, cfg: std::process::Stdio) -> &mut Self {
        self.command.stdin(cfg);
        self
    }

    fn stdout(&mut self, cfg: std::process::Stdio) -> &mut Self {
        self.command.stdout(cfg);
        self
    }

    fn stderr(&mut self, cfg: std::process::Stdio) -> &mut Self {
        self.command.stderr(cfg);
        self
    }

    fn env<K, V>(&mut self, key: K, value: V) -> &mut Self
    where
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        self.command.env(key, value);
        self
    }

    fn output_with_stdin_timeout(
        &mut self,
        stdin: &[u8],
        timeout: std::time::Duration,
    ) -> std::io::Result<std::process::Output> {
        use std::io::{Read, Write};
        use std::time::{Duration, Instant};

        let mut child = self.command.spawn()?;
        let child_stdin = child.stdin.take();
        let child_stdout = child.stdout.take();
        let child_stderr = child.stderr.take();
        let deadline = Instant::now() + timeout;

        // Write stdin and drain stdout/stderr concurrently without blocking on
        // orphaned grandchild descriptors when a timed-out hook is killed.
        let writer_stdin = stdin.to_vec();
        let writer = child_stdin.map(|mut pipe| {
            std::thread::spawn(move || {
                let _ = pipe.write_all(&writer_stdin);
            })
        });
        let (out_tx, out_rx) = std::sync::mpsc::channel();
        if let Some(mut pipe) = child_stdout {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                let _ = out_tx.send(buf);
            });
        }
        let (err_tx, err_rx) = std::sync::mpsc::channel();
        if let Some(mut pipe) = child_stderr {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                let _ = err_tx.send(buf);
            });
        }

        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                drop(writer);
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "hook command timed out",
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        };

        if let Some(handle) = writer {
            let _ = handle.join();
        }
        let stdout = out_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap_or_default();
        let stderr = err_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap_or_default();
        Ok(std::process::Output {
            status,
            stdout,
            stderr,
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{HookRunResult, HookRunner};
    use crate::config::{RuntimeFeatureConfig, RuntimeHookConfig};

    #[test]
    fn allows_exit_code_zero_and_captures_stdout() {
        let runner = HookRunner::new(RuntimeHookConfig::new(
            vec![shell_snippet("printf 'pre ok'")],
            Vec::new(),
        ));

        let result = runner.run_pre_tool_use("Read", r#"{"path":"README.md"}"#);

        assert_eq!(result, HookRunResult::allow(vec!["pre ok".to_string()]));
    }

    #[test]
    fn denies_exit_code_two() {
        let runner = HookRunner::new(RuntimeHookConfig::new(
            vec![shell_snippet("printf 'blocked by hook'; exit 2")],
            Vec::new(),
        ));

        let result = runner.run_pre_tool_use("Bash", r#"{"command":"pwd"}"#);

        assert!(result.is_denied());
        assert_eq!(result.messages(), &["blocked by hook".to_string()]);
    }

    #[test]
    fn warns_for_other_non_zero_statuses() {
        let runner = HookRunner::from_feature_config(&RuntimeFeatureConfig::default().with_hooks(
            RuntimeHookConfig::new(
                vec![shell_snippet("printf 'warning hook'; exit 1")],
                Vec::new(),
            ),
        ));

        let result = runner.run_pre_tool_use("Edit", r#"{"file":"src/lib.rs"}"#);

        assert!(!result.is_denied());
        assert!(result
            .messages()
            .iter()
            .any(|message| message.contains("allowing tool execution to continue")));
    }

    #[test]
    fn runs_lifecycle_hook_events_and_supports_prompt_deny() {
        let config = RuntimeHookConfig::default()
            .with_user_prompt_submit(vec![shell_snippet("printf 'blocked prompt'; exit 2")])
            .with_session_start(vec![shell_snippet("printf \"start:$HOOK_EVENT\"")])
            .with_session_fork(vec![shell_snippet(
                "printf \"fork:$HOOK_EVENT:$HOOK_TOOL_NAME\"",
            )])
            .with_stop(vec![shell_snippet(
                "printf \"stop:$HOOK_EVENT:$HOOK_TOOL_NAME\"",
            )]);
        let runner = HookRunner::new(config);

        let prompt_result = runner.run_user_prompt_submit("drop db");
        assert!(prompt_result.is_denied());
        assert_eq!(prompt_result.messages(), &["blocked prompt".to_string()]);

        let start = runner.run_session_start("s1");
        assert!(!start.is_denied());
        assert_eq!(start.messages(), &["start:SessionStart".to_string()]);

        let fork = runner.run_session_fork("s1", "s2");
        assert_eq!(fork.messages(), &["fork:SessionFork:s2".to_string()]);

        let stop = runner.run_stop("end_turn");
        assert_eq!(stop.messages(), &["stop:Stop:end_turn".to_string()]);
    }

    #[test]
    fn times_out_hung_hook_and_bounds_warning_output() {
        let runner = HookRunner::new(RuntimeHookConfig::new(
            vec![shell_snippet("sleep 5")],
            Vec::new(),
        ))
        .with_timeout(std::time::Duration::from_millis(120));

        let started = std::time::Instant::now();
        let result = runner.run_pre_tool_use("Bash", r#"{"command":"ls"}"#);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert!(!result.is_denied());
        assert!(result.messages()[0].contains("timed out after 120ms"));

        let warning = super::format_hook_warning("echo", 1, None, &"e".repeat(1000));
        assert!(warning.len() < 650);
    }

    #[cfg(windows)]
    fn shell_snippet(script: &str) -> String {
        script.replace('\'', "\"")
    }

    #[cfg(not(windows))]
    fn shell_snippet(script: &str) -> String {
        script.to_string()
    }
}
