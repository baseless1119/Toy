# PARITY GAP ANALYSIS

Scope: read-only comparison between the original TypeScript source at `/home/bellman/Workspace/claude-code/src/` and the Rust port under `rust/crates/`.

Method: compared feature surfaces, registries, entrypoints, and runtime plumbing only. No TypeScript source was copied.

## Executive summary

The Rust port has a good foundation for:
- Anthropic API/OAuth basics
- local conversation/session state
- a core tool loop
- MCP stdio/bootstrap support
- CLAUDE.md discovery
- a small but usable built-in tool set

It is **not feature-parity** with the TypeScript CLI.

Largest gaps:
- **plugins** are effectively absent in Rust
- **hooks** are parsed but not executed in Rust
- **CLI breadth** is much narrower in Rust
- **skills** are local-file only in Rust, without the TS registry/bundled pipeline
- **assistant orchestration** lacks TS hook-aware orchestration and remote/structured transports
- **services** beyond core API/OAuth/MCP are mostly missing in Rust

---

## tools/

### TS exists
Evidence:
- `src/tools/` contains broad tool families including `AgentTool`, `AskUserQuestionTool`, `BashTool`, `ConfigTool`, `FileReadTool`, `FileWriteTool`, `GlobTool`, `GrepTool`, `LSPTool`, `ListMcpResourcesTool`, `MCPTool`, `McpAuthTool`, `ReadMcpResourceTool`, `RemoteTriggerTool`, `ScheduleCronTool`, `SkillTool`, `Task*`, `Team*`, `TodoWriteTool`, `ToolSearchTool`, `WebFetchTool`, `WebSearchTool`.
- Tool execution/orchestration is split across `src/services/tools/StreamingToolExecutor.ts`, `src/services/tools/toolExecution.ts`, `src/services/tools/toolHooks.ts`, and `src/services/tools/toolOrchestration.ts`.

### Rust exists
Evidence:
- Tool registry is centralized in `rust/crates/tools/src/lib.rs` via `mvp_tool_specs()`.
- Current built-ins include shell/file/search/web/todo/skill/agent/config/notebook/repl/powershell primitives.
- Runtime execution is wired through `rust/crates/tools/src/lib.rs` and `rust/crates/runtime/src/conversation.rs`.

### Missing or broken in Rust
- No Rust equivalents for major TS tools such as `AskUserQuestionTool`, `LSPTool`, `ListMcpResourcesTool`, `MCPTool`, `McpAuthTool`, `ReadMcpResourceTool`, `RemoteTriggerTool`, `ScheduleCronTool`, `Task*`, `Team*`, and several workflow/system tools.
- Rust tool surface is still explicitly an MVP registry, not a parity registry.
- Rust lacks TS’s layered tool orchestration split.

**Status:** partial core only.

---

## hooks/

### TS exists
Evidence:
- Hook command surface under `src/commands/hooks/`.
- Runtime hook machinery in `src/services/tools/toolHooks.ts` and `src/services/tools/toolExecution.ts`.
- TS supports `PreToolUse`, `PostToolUse`, and broader hook-driven behaviors configured through settings and documented in `src/skills/bundled/updateConfig.ts`.

### Rust exists
Evidence:
- Hook config is parsed and merged in `rust/crates/runtime/src/config.rs`.
- Hook config can be inspected via Rust config reporting in `rust/crates/commands/src/lib.rs` and `rust/crates/rusty-claude-cli/src/main.rs`.
- Prompt guidance mentions hooks in `rust/crates/runtime/src/prompt.rs`.

### Missing or broken in Rust
- No actual hook execution pipeline in `rust/crates/runtime/src/conversation.rs`.
- No PreToolUse/PostToolUse mutation/deny/rewrite/result-hook behavior.
- No Rust `/hooks` parity command.

**Status:** config-only; runtime behavior missing.

---

## plugins/

### TS exists
Evidence:
- Built-in plugin scaffolding in `src/plugins/builtinPlugins.ts` and `src/plugins/bundled/index.ts`.
- Plugin lifecycle/services in `src/services/plugins/PluginInstallationManager.ts` and `src/services/plugins/pluginOperations.ts`.
- CLI/plugin command surface under `src/commands/plugin/` and `src/commands/reload-plugins/`.

### Rust exists
Evidence:
- No dedicated plugin subsystem appears under `rust/crates/`.
- Repo-wide Rust references to plugins are effectively absent beyond text/help mentions.

### Missing or broken in Rust
- No plugin loader.
- No marketplace install/update/enable/disable flow.
- No `/plugin` or `/reload-plugins` parity.
- Trusted runtime manifests now support explicitly host-bound in-process tools and observational AgentEvent hooks, with atomic replacement and structured diagnostics (see `docs/EXTENSIONS.md`). No automatic plugin loading, provider schema publishing, command/MCP extension registration, or mutable session/context/model/UI hooks yet.

**Status:** missing.

---

## skills/ and CLAUDE.md discovery

### TS exists
Evidence:
- Skill loading/registry pipeline in `src/skills/loadSkillsDir.ts`, `src/skills/bundledSkills.ts`, and `src/skills/mcpSkillBuilders.ts`.
- Bundled skills under `src/skills/bundled/`.
- Skills command surface under `src/commands/skills/`.

### Rust exists
Evidence:
- `Skill` tool in `rust/crates/tools/src/lib.rs` resolves and reads local `SKILL.md` files (a separate legacy entry, not a unified registry).
- `runtime::ResourceLoader` supplies bounded name/description/origin/path indexes for `.toy/skills/*.md` to CLI/GUI; explicit process-level canonical-root grants, source/conflict diagnostics, and real `read_file` results provide progressive disclosure without implicit full-body injection. See [Skills boundaries](docs/SKILLS.md).
- CLAUDE.md discovery is implemented in `rust/crates/runtime/src/prompt.rs`.
- Rust supports `/memory` and `/init` via `rust/crates/commands/src/lib.rs` and `rust/crates/rusty-claude-cli/src/main.rs`.

### Missing or broken in Rust
- No bundled skill registry equivalent.
- No `/skills` command.
- No MCP skill-builder pipeline.
- No TS-style live skill discovery/reload/change handling.
- No comparable session-memory / team-memory integration around skills.

**Status:** local-file skill loading plus trusted metadata-first CLI/GUI disclosure; no bundled registry, dynamic reload, or complete trust UI.

---

## cli/

### TS exists
Evidence:
- Large command surface under `src/commands/` including `agents`, `hooks`, `mcp`, `memory`, `model`, `permissions`, `plan`, `plugin`, `resume`, `review`, `skills`, `tasks`, and many more.
- Structured/remote transport stack in `src/cli/structuredIO.ts`, `src/cli/remoteIO.ts`, and `src/cli/transports/*`.
- CLI handler split in `src/cli/handlers/*`.

### Rust exists
Evidence:
- Shared slash command registry in `rust/crates/commands/src/lib.rs`.
- Rust slash commands currently cover `help`, `status`, `compact`, `model`, `permissions`, `clear`, `cost`, `resume`, `config`, `memory`, `init`, `diff`, `version`, `export`, `session`.
- Main CLI/repl/prompt handling lives in `rust/crates/rusty-claude-cli/src/main.rs`.

### Missing or broken in Rust
- Missing major TS command families: `/agents`, `/hooks`, `/mcp`, `/plugin`, `/skills`, `/plan`, `/review`, `/tasks`, and many others.
- No Rust equivalent to TS structured IO / remote transport layers.
- No TS-style handler decomposition for auth/plugins/MCP/agents.
- JSON prompt mode is improved on this branch, but still not clean transport parity: empirical verification shows tool-capable JSON output can emit human-readable tool-result lines before the final JSON object.

**Status:** functional local CLI core, much narrower than TS.

---

## assistant/ (agentic loop, streaming, tool calling)

Pi-specific reassessment (pinned 1.5.1 docs/published source, not an audit of upstream main): see `docs/PI_COMPARISON.md`. Shared Runtime text callbacks now deliver real CLI/GUI SSE previews before provider completion; opt-in JSONL `--stream-events` exposes delta-only text and existing Toy Runtime turn boundaries, preserving default wire output. Previews never rebuild canonical history. This is not full Pi message/block event parity; legacy clients can use buffered callback adaptation, and existing Toy hosts still prioritize whole queued run_turn calls. An opt-in Runtime-only run_turn_in_batch_with_steering API now polls one input after a complete assistant/tool iteration and automatic verification, records canonical user input and continues before completion; it shares the original turn context, cancellation and model-call budget. Opt-in JSONL --inner-steering now adopts it with an independent short input lock, 64 queued+transferred outstanding inputs, post-Runtime steering_recorded events, and incorporation receipts sharing the current owner's frozen execution/save outcome. Default wire, scheduling and query shapes remain unchanged; injected inputs do not gain fabricated lifecycles or independent answers. GUI now adopts the same Runtime boundary with a per-canonical-project/session queue, 64 queued+transferred capacity, fresh independent-owner tokens, post-save frozen UI receipt groups, interrupt-on-stop/exit and separate cancel-current preserving pending inputs. Canonical owner checkpoints replace previews; bounded non-persistent UI receipts never restore history, and permission replies have separate serialized channels. Interactive CLI now keeps a single LineEditor/stdin owner and a main-thread Runtime, with explicit steering/default follow-up, 64 queued+transferred capacity, fresh-token owners, canonical saves and frozen terminal receipt groups. A shared approval-ID broker also serves auxiliary slash runtimes; bare y/yes never approves, stale replies fail closed, EOF drains accepted work but denies approvals, and explicit exit interrupts. Busy legacy slash commands are rejected, not converted into prompts; unsaved Runtime state must checkpoint before session/config commands. Terminal notices are neither stable machine wire nor durable input receipts, and asynchronous prompt/draft rendering is not a tested TUI visual guarantee. See docs/STEERING_HOST_CONTRACT.md; this is not Pi RPC parity. Read-only JSONL get_state/get_capabilities now expose configured features, live host scheduling/cancellation phases and explicitly checkpoint-only canonical Runtime metadata; they neither reconstruct history from disk/previews nor provide Pi's full state/history/management API. Queries do not execute providers, queue turns or retry persistence; last_turn_save is an attempt result, not a transaction/durability guarantee. Multi-writer protection remains a Toy reliability need, not a claimed existing Pi guarantee.

### TS exists
Evidence:
- Assistant/session surface at `src/assistant/sessionHistory.ts`.
- Tool orchestration in `src/services/tools/StreamingToolExecutor.ts`, `src/services/tools/toolExecution.ts`, `src/services/tools/toolOrchestration.ts`.
- Remote/structured streaming layers in `src/cli/structuredIO.ts` and `src/cli/remoteIO.ts`.

### Rust exists
Evidence:
- Core loop in `rust/crates/runtime/src/conversation.rs`.
- Stream/tool event translation in `rust/crates/rusty-claude-cli/src/main.rs`.
- Session persistence in `rust/crates/runtime/src/session.rs`.
- Runtime-owned lossless Session Tree, atomic validated resume/fork, branch metadata, compaction/model/system entries and tree-first state persistence in `rust/crates/runtime/src/{session_tree,session_store,conversation}.rs` (see `docs/SESSIONS.md`). Legacy linear JSON and display-tree migration remain supported. CLI/GUI restore/edit/rebuild/save paths now retain the full tree; lists include tree-only sessions and external paths have authoritative sidecars. GUI stop/exit waits for canonical worker completion, with failed-save state retained per project/session. JSONL offers opt-in `--session-store` routing to existing managed IDs within a fixed project, with atomic in-memory selection and batch-bound queued turns; default IDs remain metadata. Wire session management, multi-writer locking and crash recovery remain pending.

### Missing or broken in Rust
- No TS-style hook-aware orchestration layer.
- No TS structured/remote assistant transport stack.
- No richer TS assistant/session-history/background-task integration.
- JSON output path is no longer single-turn only on this branch, but output cleanliness still lags TS transport expectations.

**Status:** strong core loop, missing orchestration layers.

---

## services/ (API client, auth, models, MCP)

### TS exists
Evidence:
- API services under `src/services/api/*`.
- OAuth services under `src/services/oauth/*`.
- MCP services under `src/services/mcp/*`.
- Additional service layers for analytics, prompt suggestion, session memory, plugin operations, settings sync, policy limits, team memory sync, notifier, voice, and more under `src/services/*`.

### Rust exists
Evidence:
- Core Anthropic API client in `rust/crates/api/src/{client,error,sse,types}.rs`.
- OAuth support in `rust/crates/runtime/src/oauth.rs`.
- MCP config/bootstrap/client support in `rust/crates/runtime/src/{config,mcp,mcp_client,mcp_stdio}.rs`.
- Usage accounting in `rust/crates/runtime/src/usage.rs`.
- Remote upstream-proxy support in `rust/crates/runtime/src/remote.rs`.

### Missing or broken in Rust
- Most TS service ecosystem beyond core messaging/auth/MCP is absent.
- No TS-equivalent plugin service layer.
- No TS-equivalent analytics/settings-sync/policy-limit/team-memory subsystems.
- No TS-style MCP connection-manager/UI layer.
- Model/provider ergonomics remain thinner than TS.

**Status:** core foundation exists; broader service ecosystem missing.

---

## Shared Runtime host convergence (2026-11-12)

- CLI/GUI/Feishu restore the full canonical Session Tree rather than reconstructing history from a linear export or rendered output.
- Feishu now serializes turns and `/new` through one worker, saves tree/export before replies, retains failed checkpoints in memory, and fails closed on corrupt trees/routes. New candidates are installed only after tree and mapping writes succeed; delivery failure does not rerun the provider. See [Feishu lifecycle boundaries](docs/FEISHU.md).
- This is not TS/Pi wire parity, multi-writer coordination, a persistent input/reply ledger, or a Feishu steering/cancellation interface. Mapping writes remain ordinary JSON file writes; no cross-file transaction, shutdown drain, or power-loss guarantee is claimed.

## Critical bug status in this worktree

### Fixed
- **Prompt mode tools enabled**
  - `rust/crates/rusty-claude-cli/src/main.rs` now constructs prompt mode with `LiveCli::new(model, true, ...)`.
- **Default permission mode = DangerFullAccess**
  - Runtime default now resolves to `DangerFullAccess` in `rust/crates/rusty-claude-cli/src/main.rs`.
  - Clap default also uses `DangerFullAccess` in `rust/crates/rusty-claude-cli/src/args.rs`.
  - Init template writes `dontAsk` in `rust/crates/rusty-claude-cli/src/init.rs`.
- **Streaming `{}` tool-input prefix bug**
  - `rust/crates/rusty-claude-cli/src/main.rs` now strips the initial empty object only for streaming tool input, while preserving legitimate `{}` in non-stream responses.
- **Unlimited max_iterations**
  - Verified at `rust/crates/runtime/src/conversation.rs` with `usize::MAX`.

### Remaining notable parity issue
- **JSON prompt output cleanliness**
  - Tool-capable JSON mode now loops, but empirical verification still shows pre-JSON human-readable tool-result output when tools fire.
