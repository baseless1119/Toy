//! Project-scoped MCP hosts shared by sessions and their background agents.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, TryLockError};
use std::time::Duration;

use api::ToolDefinition;
use runtime::{ConfigLoader, ManagedMcpTool, McpServerManager, ToolExecutor};

use crate::{mcp_tool_definitions, McpToolExecutor};

const MCP_TOOL_PREFIX: &str = "mcp__";
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(30);

struct McpHost {
    root: PathBuf,
    tools: Vec<ManagedMcpTool>,
    executor: Mutex<Option<McpToolExecutor>>,
}

/// A session's MCP host. Reloading another project (or this project in settings)
/// cannot replace the tools or processes behind an existing session's handle.
#[derive(Clone)]
pub struct McpHostHandle(Arc<McpHost>);

impl std::fmt::Debug for McpHostHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpHostHandle")
            .field("root", &self.0.root)
            .field("tool_count", &self.tool_count())
            .finish_non_exhaustive()
    }
}

type HostSlot = Arc<Mutex<Option<McpHostHandle>>>;

fn hosts() -> &'static Mutex<BTreeMap<PathBuf, HostSlot>> {
    static HOSTS: OnceLock<Mutex<BTreeMap<PathBuf, HostSlot>>> = OnceLock::new();
    HOSTS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Boots or reuses the host for this project. Callers retain the returned
/// handle for both tool definitions and execution, including background work.
pub fn initialize(root: &Path) -> Result<McpHostHandle, String> {
    load_host(root, false, &ConfigLoader::default_for(root))
}

/// Re-discovers only this project's tools. Existing sessions keep their host;
/// newly prepared sessions use the replacement.
pub fn refresh(root: &Path) -> Result<usize, String> {
    load_host(root, true, &ConfigLoader::default_for(root)).map(|host| host.tool_count())
}

fn load_host(root: &Path, reload: bool, loader: &ConfigLoader) -> Result<McpHostHandle, String> {
    let root = normalize_root(root);
    let slot = {
        let mut hosts = hosts()
            .lock()
            .map_err(|_| "MCP 宿主状态锁已损坏".to_string())?;
        hosts.entry(root.clone()).or_default().clone()
    };
    // Serialize startup only within this project; discovery must not hold the
    // registry lock or block snapshots and initialization of other projects.
    let mut active = slot
        .lock()
        .map_err(|_| "MCP 项目状态锁已损坏".to_string())?;
    if !reload {
        if let Some(host) = active.as_ref() {
            return Ok(host.clone());
        }
    }
    let config = loader.load().map_err(|error| error.to_string())?;
    let host = bootstrap(root, &config)?;
    *active = Some(host.clone());
    Ok(host)
}

fn normalize_root(root: &Path) -> PathBuf {
    std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
}

fn bootstrap(root: PathBuf, config: &runtime::RuntimeConfig) -> Result<McpHostHandle, String> {
    let (tools, executor) = if config.mcp().servers().is_empty() {
        (Vec::new(), None)
    } else {
        let manager =
            McpServerManager::from_runtime_config(config).with_working_directory(root.clone());
        let mut executor = McpToolExecutor::new(manager).map_err(|error| error.to_string())?;
        // Discovery and calls must use the same runtime: child pipes are
        // registered with the runtime that spawned them.
        let tools = executor.discover_tools(DISCOVERY_TIMEOUT)?;
        (tools, Some(executor))
    };

    Ok(McpHostHandle(Arc::new(McpHost {
        root,
        tools,
        executor: Mutex::new(executor),
    })))
}

/// A read-only view of one project's loaded tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpSnapshot {
    pub root: PathBuf,
    pub tools: Vec<String>,
}

/// Returns this project's snapshot without triggering discovery.
#[must_use]
pub fn snapshot(root: &Path) -> Option<McpSnapshot> {
    let slot = hosts().lock().ok()?.get(&normalize_root(root))?.clone();
    // Settings renders snapshots on the UI thread while discovery runs in the
    // background. A busy project is temporarily reported as loading.
    let active = slot.try_lock().ok()?;
    let host = active.as_ref()?;
    let mut tools = host
        .0
        .tools
        .iter()
        .map(|tool| tool.qualified_name.clone())
        .collect::<Vec<_>>();
    tools.sort();
    Some(McpSnapshot {
        root: host.0.root.clone(),
        tools,
    })
}

impl McpHostHandle {
    #[must_use]
    pub fn tool_count(&self) -> usize {
        self.0.tools.len()
    }

    #[must_use]
    pub fn tool_definitions(&self) -> Vec<ToolDefinition> {
        mcp_tool_definitions(&self.0.tools)
    }

    #[must_use]
    pub fn is_tool(&self, name: &str) -> bool {
        name.starts_with(MCP_TOOL_PREFIX)
            && self.0.tools.iter().any(|tool| tool.qualified_name == name)
    }

    /// Built-in tools return None; unknown MCP names fail within this host.
    #[must_use]
    pub fn execute(&self, name: &str, input: &str) -> Option<Result<String, String>> {
        self.execute_inner(name, input, None)
    }

    /// Waits for this project's executor and its response with the caller's
    /// cancellation token and deadline. Does not use the process working directory.
    #[must_use]
    pub fn execute_with_context(
        &self,
        name: &str,
        input: &str,
        context: &runtime::RunContext,
    ) -> Option<Result<String, String>> {
        self.execute_inner(name, input, Some(context))
    }

    fn execute_inner(
        &self,
        name: &str,
        input: &str,
        context: Option<&runtime::RunContext>,
    ) -> Option<Result<String, String>> {
        if !name.starts_with(MCP_TOOL_PREFIX) {
            return None;
        }
        Some((|| {
            if !self.is_tool(name) {
                return Err(format!("当前项目未启用 MCP 工具: {name}"));
            }
            let mut executor = if let Some(context) = context {
                loop {
                    if context.is_cancelled() {
                        return Err(crate::mcp_context_error(context).to_string());
                    }
                    match self.0.executor.try_lock() {
                        Ok(executor) => break executor,
                        Err(TryLockError::WouldBlock) => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(TryLockError::Poisoned(_)) => {
                            return Err("MCP 执行器状态锁已损坏".to_string());
                        }
                    }
                }
            } else {
                self.0
                    .executor
                    .lock()
                    .map_err(|_| "MCP 执行器状态锁已损坏".to_string())?
            };
            let executor = executor
                .as_mut()
                .ok_or_else(|| "当前项目没有可用的 MCP 执行器".to_string())?;
            match context {
                Some(context) => executor.execute_with_context(name, input, context),
                None => executor.execute(name, input),
            }
            .map_err(|error| error.to_string())
        })())
    }
}

#[cfg(test)]
mod tests;
