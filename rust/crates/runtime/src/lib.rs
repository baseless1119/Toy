mod bash;
mod bootstrap;
mod checkpoint;
mod compact;
mod config;
mod conversation;
mod extension_execution;
mod extensions;
mod file_ops;
mod hooks;
mod json;
mod jsonl;
mod mcp;
mod mcp_client;
mod mcp_stdio;
mod permissions;
mod process_trace;
mod prompt;
mod protocol;
mod queue;
mod remote;
mod resources;
pub mod sandbox;
mod session;
pub mod session_store;
mod session_tree;
pub mod task_journal;
mod tool_process;
mod usage;

pub use bash::{execute_bash, execute_bash_with_context, BashCommandInput, BashCommandOutput};
pub use bootstrap::{BootstrapPhase, BootstrapPlan};
pub use checkpoint::{
    checkpoint_summary, list_checkpoints, undo_checkpoint_by_id, undo_latest_checkpoint,
    CheckpointSummary, FileSnapshot, RestoreReport, TurnCheckpoint, TurnCheckpointRecorder,
};
pub use compact::{
    compact_session, estimate_session_tokens, estimate_text_tokens, format_compact_summary,
    get_compact_continuation_message, should_compact, truncate_oversized_tool_results_with_bytes,
    CompactionConfig, CompactionRecord, CompactionResult, TokenBudget,
};
pub use config::{
    home_dir, ConfigEntry, ConfigError, ConfigLoader, ConfigSource, McpClaudeAiProxyServerConfig,
    McpConfigCollection, McpOAuthConfig, McpRemoteServerConfig, McpSdkServerConfig,
    McpServerConfig, McpStdioServerConfig, McpTransport, McpWebSocketServerConfig,
    ResolvedPermissionMode, RuntimeConfig, RuntimeFeatureConfig, RuntimeHookConfig,
    ScopedMcpServerConfig,
};
pub use conversation::{
    auto_compaction_threshold_from_env, AgentEvent, ApiClient, ApiRequest, AssistantEvent,
    AutoCompactionEvent, ConversationRuntime, RunContext, RuntimeError, StaticToolExecutor,
    ToolError, ToolExecutor, ToolResult, TurnSummary,
};
pub use extension_execution::{
    extension_event_name, qualified_tool_name, ExtensionDiagnostic, ExtensionError,
    ExtensionErrorCode, ExtensionRuntime, EXTENSION_TOOL_PREFIX,
};
pub use extensions::{ExtensionRegistry, ExtensionSpec};
pub use file_ops::{
    edit_file, edit_file_in, glob_search, glob_search_in, grep_search, grep_search_in, read_file,
    read_file_in, read_file_in_bounded, resolve_within_root, write_file, write_file_in,
    EditFileOutput, GlobSearchOutput, GrepSearchInput, GrepSearchOutput, ReadFileOutput,
    StructuredPatchHunk, TextFilePayload, WriteFileOutput,
};
pub use hooks::{HookEvent, HookRunResult, HookRunner};
pub use jsonl::serve_jsonl;
pub use mcp::{
    mcp_server_signature, mcp_tool_name, mcp_tool_prefix, normalize_name_for_mcp,
    scoped_mcp_config_hash, unwrap_ccr_proxy_url,
};
pub use mcp_client::{
    McpClaudeAiProxyTransport, McpClientAuth, McpClientBootstrap, McpClientTransport,
    McpRemoteTransport, McpSdkTransport, McpStdioTransport,
};
pub use mcp_stdio::{
    is_stateless_initialize_rejection, spawn_mcp_stdio_process, JsonRpcError, JsonRpcId,
    JsonRpcRequest, JsonRpcResponse, ManagedMcpTool, McpInitializeClientInfo, McpInitializeParams,
    McpInitializeResult, McpInitializeServerInfo, McpListResourcesParams, McpListResourcesResult,
    McpListToolsParams, McpListToolsResult, McpReadResourceParams, McpReadResourceResult,
    McpResource, McpResourceContents, McpServerManager, McpServerManagerError, McpServerState,
    McpStdioProcess, McpTool, McpToolCallContent, McpToolCallParams, McpToolCallResult,
    UnsupportedMcpServer, MCP_DEFAULT_PROTOCOL_VERSION, MCP_STATELESS_PROTOCOL_VERSION,
};
pub use permissions::{
    PermissionMode, PermissionOutcome, PermissionPolicy, PermissionPromptDecision,
    PermissionPrompter, PermissionRequest,
};
pub use prompt::{
    apply_user_instruction_layers, load_system_prompt, load_system_prompt_with_extra_sections,
    load_system_prompt_with_injection, load_system_prompt_with_user_instructions,
    load_user_instructions, parse_injection, prepend_bullets, render_user_instructions,
    resolve_user_instructions_path, split_user_instructions, ContextFile, InjectedSections,
    InjectionOptions, ProjectContext, PromptBuildError, SystemPromptBuilder, UserInstructions,
    DEFAULT_USER_INSTRUCTIONS_FILE, DEFAULT_USER_INSTRUCTIONS_TEMPLATE,
    SYSTEM_PROMPT_DYNAMIC_BOUNDARY,
};
pub use protocol::{ProtocolError, ProtocolEvent, ProtocolMessage};
pub use queue::{QueuedTurn, RunQueue, TurnQueue};
pub use remote::{
    inherited_upstream_proxy_env, no_proxy_list, read_token, upstream_proxy_ws_url,
    RemoteSessionContext, UpstreamProxyBootstrap, UpstreamProxyState, DEFAULT_REMOTE_BASE_URL,
    DEFAULT_SESSION_TOKEN_PATH, DEFAULT_SYSTEM_CA_BUNDLE, NO_PROXY_HOSTS, UPSTREAM_PROXY_ENV_KEYS,
};
pub use resources::{
    ResourceDescriptor, ResourceDiagnostic, ResourceDiagnosticCode, ResourceKind, ResourceLoader,
    ResourceOrigin, SkillIndex, TRUSTED_SKILL_ROOTS_ENV,
};
pub use session::{
    ContentBlock, ConversationMessage, MessageRole, Session, SessionError, SessionMeta,
    SessionStats, CURRENT_SESSION_VERSION,
};
pub use session_store::{
    create_session, delete_session, extract_session_search_snippet, fork_session, list_sessions,
    load_or_migrate_session_tree, load_session, load_session_state, load_session_state_from_path,
    load_session_tree, new_session_id, save_session, save_session_state,
    save_session_state_to_path, save_session_title, save_session_tree, search_session_contents,
    session_tree_path, session_tree_path_for, sessions_dir, set_session_pinned, SessionSummary,
};
pub use session_tree::{
    SessionBranchMetadata, SessionContextMessage, SessionEntry, SessionEntryKind, SessionTree,
};
pub use usage::{
    format_usd, pricing_for_model, ExternalUsageRecord, ModelPricing, StreamMetrics,
    StreamMetricsRecorder, TokenUsage, UsageBreakdown, UsageCostEstimate, UsageTracker,
};

#[cfg(test)]
pub(crate) fn test_env_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Hide the console window that Windows flashes when a GUI process spawns a
/// child process. No-op on other platforms.
pub fn hide_console_window(command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = command;
    }
}
