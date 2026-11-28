# Process lifecycle diagnostics

`TOY_PROCESS_TRACE=1` enables opt-in diagnostics for context-aware runtime bash execution (`execute_bash_with_context`), including JSONL-hosted tools. Unset, `0`, and values other than exactly `1` produce no trace output. The legacy `execute_bash` path is not instrumented.

Diagnostics go to **stderr**, one JSON object per flushed line. JSONL stdout remains protocol-only. This is a debugging format, not a new versioned RPC event or a tool result; hosts that require empty stderr should leave it disabled. Other host errors can still appear on stderr.

Examples:

```powershell
$env:TOY_PROCESS_TRACE = '1'
toy jsonl 2> process-trace.jsonl
# Supply JSONL requests on stdin, as usual.
Remove-Item Env:TOY_PROCESS_TRACE
```

```sh
TOY_PROCESS_TRACE=1 toy jsonl 2>process-trace.jsonl
```

Enabling diagnostics does not change permission policy or add an interactive approval channel to JSONL. Only bash calls authorized by the host's existing policy reach this execution trace.

Each record has only these fields:

| Field | Meaning |
| --- | --- |
| `kind` | `toy.process_trace` |
| `host_pid` | Runtime host process ID |
| `trace_id` | Per-host execution counter; pair with host PID |
| `child_pid` | Root PID when known, otherwise null (historical builds also recorded helper PIDs); diagnostic only, never a safe termination handle |
| `stage` | Static lifecycle label |
| `elapsed_ms` | Monotonic milliseconds since this execution's trace began |
| `exit_code` | Windows root reap exit code when available, otherwise null (historical builds recorded helper exit codes) |

No command text, output, cwd, environment values, API credentials, run/session metadata, or arbitrary error messages are included. PIDs and timings are still operational metadata; treat collected logs appropriately. Closed diagnostic sinks are best-effort and do not fail the turn. The sink must still be drained: like other synchronous stderr diagnostics, a full pipe or stalled writer can block execution. Do not enable tracing without consuming stderr.

Stages cover sandbox and shell preparation, spawn, cancellation observation, tree cleanup, Unix process group kill / Windows job termination and close, root kill/reap, reader join or abort, and runtime drop. Windows now joins real readers after closing the job; it does not abort blocking pipe reads. An abort marker in historical Windows traces only means `JoinHandle::abort` was requested, **not** that blocking IO or descendants ended. Unix still uses reader abort after process-group cleanup; `root_kill` includes Tokio's kill-and-wait operation.

## Captured Windows failure

The original strict deadline regression was reproduced with tracing:

| Stage | Elapsed |
| --- | ---: |
| `cancel_observed` | 114 ms |
| `helper_wait_nonzero` / root kill/reap / reader abort complete | 457 ms |
| `runtime_drop_begin` | 457 ms |
| `runtime_drop_done` | 300558 ms |

Thus, this instance blocked during runtime destruction, **not** the helper wait or root reap. Tokio 1.54.1's Windows process stdio uses a `Blocking<ArcFile>` adapter; aborting the async reader does not cancel an already-running blocking read. This explains why async task abort alone cannot guarantee a prompt runtime shutdown, but does not by itself identify every handle owner.

Separate native-process observation found an intermediary console process in the Git launcher subtree; temporary test-only helper output reported an unsupported descendant termination, with exit code 255. Those observations do **not** prove that this particular console process owned the pipe in the captured 300-second failure. Full paths and localized helper messages were not retained in production diagnostics.

Two shortcuts have been rejected:

- Merely bounding helper/reap/runtime shutdown returned promptly in deadline tests but previously left JSONL stderr open. This is not reliable descendant cleanup.
- Selecting the same Git installation's `usr/bin/sh.exe` instead of its `bin/sh.exe` launcher still reproduced runtime drop at 424 → 300455 ms. That experiment was fully reverted; shell selection remains unchanged.

## Windows owned foreground jobs

The approved follow-up integrates Windows-only `process-wrap` 10.0.1 (MIT OR Apache-2.0; Rust 1.87) with default features disabled, selecting Tokio JobObject + KillOnDrop + CreationFlags. A direct Windows type dependency supplies `CREATE_NO_WINDOW`. Workspace `unsafe_code = forbid` remains unchanged: OS operations use the dependency's safe APIs, not direct unsafe FFI in Toy.

The private `ToolProcess` adapter owns the job. The native root is created suspended, assigned, then resumed. Spawn/assignment/resume failure returns an IO error, with **no taskkill or unwrapped fallback**; environments that cannot assign a job can now reject a tool that older code ran without reliable cleanup. Kill-on-job-close covers error paths as well as normal scope exit. Normal foreground completion closes the job immediately after reader completion, so even quiet background descendants do not outlive the tool scope.

Cancellation terminates the job even after the root was reaped, waits for native root status, closes the job, and joins both real output readers. No reader abort or bounded runtime shutdown is used on Windows. The adapter polls/waits only the wrapper's borrowed inner native root; it does not consume completion-port messages via the job wrapper's `wait`/`try_wait`, equate a notification with whole-job exit, or use `into_inner` to discard ownership. Pipe EOF and no delayed descendant effects are independently tested.

Windows tests use the current Rust test executable as a native three-generation fixture: root and intermediary exit early while the grandchild holds both pipes; explicit termination closes both pipes and prevents a delayed write. A separate quiet-descendant fixture validates kill-on-close without output-pipe ownership: a private loopback connection remains open while the grandchild lives, and the test requires real EOF/reset after closing the job as well as no delayed write. It uses an OS-assigned local port, not a remote service. An injected wrapper installation error occurs before assignment/resume, proving that this failure path does not run the suspended command or fall back. Fixtures use per-child arguments/environment and temporary directories, not global environment mutation, developer paths or remote APIs.

Scope is context-aware foreground bash (`execute_bash_with_context`), shared by runtime hosts. Legacy `execute_bash` (including explicit background execution), MCP server lifetimes, external brokers/services and processes outside the owned job are not covered. A job is lifecycle ownership, **not a security sandbox** or side-effect rollback mechanism. Unix process-group behavior is unchanged.

Final local gate and repetition results are recorded in [OPTIMIZATION_PLAN.md](OPTIMIZATION_PLAN.md); the captured failures above remain historical evidence, not claims about the new implementation. Local results do not establish remote CI status or universal cleanup under privileged interference.
