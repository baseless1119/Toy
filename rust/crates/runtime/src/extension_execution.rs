//! Explicit, in-process extension bindings. Manifests never execute entrypoints.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::{AgentEvent, ExtensionRegistry, RunContext, ToolResult};

pub const EXTENSION_TOOL_PREFIX: &str = "ext__";
const MAX_DIAGNOSTICS: usize = 128;
const EVENTS: &[&str] = &[
    "agent_start",
    "agent_end",
    "agent_settled",
    "agent_error",
    "turn_start",
    "turn_end",
    "text_delta",
    "context_budget",
    "tool_start",
    "tool_update",
    "tool_end",
    "verification_start",
    "verification_end",
    "compaction_start",
    "compaction_end",
];

/// Stable observation names, independent of provider stream formats.
#[must_use]
pub fn extension_event_name(event: &AgentEvent) -> &'static str {
    match event {
        AgentEvent::AgentStart => "agent_start",
        AgentEvent::AgentEnd => "agent_end",
        AgentEvent::AgentSettled => "agent_settled",
        AgentEvent::AgentError(_) => "agent_error",
        AgentEvent::TurnStart => "turn_start",
        AgentEvent::TurnEnd => "turn_end",
        AgentEvent::TextDelta(_) => "text_delta",
        AgentEvent::ContextBudget { .. } => "context_budget",
        AgentEvent::ToolCallStart { .. } => "tool_start",
        AgentEvent::ToolCallUpdate { .. } => "tool_update",
        AgentEvent::ToolCallEnd { .. } => "tool_end",
        AgentEvent::VerificationStart { .. } => "verification_start",
        AgentEvent::VerificationEnd { .. } => "verification_end",
        AgentEvent::CompactionStart => "compaction_start",
        AgentEvent::CompactionEnd { .. } => "compaction_end",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionErrorCode {
    UnknownExtension,
    UndeclaredTool,
    UndeclaredEvent,
    UnsupportedEvent,
    DuplicateBinding,
    MissingBinding,
    ToolConflict,
    InvalidToolName,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionError {
    pub code: ExtensionErrorCode,
    pub message: String,
}
impl ExtensionError {
    fn new(code: ExtensionErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}
impl fmt::Display for ExtensionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}
impl std::error::Error for ExtensionError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionDiagnostic {
    pub code: String,
    pub extension: String,
    pub event: String,
    pub run_id: String,
    pub message: String,
}

type ToolHandler = Box<dyn FnMut(&str, &RunContext) -> ToolResult + Send>;
type EventHandler = Box<dyn FnMut(&AgentEvent, &RunContext) -> Result<(), String> + Send>;

#[derive(Default)]
pub(crate) struct ExtensionHooks {
    handlers: BTreeMap<(String, String), EventHandler>,
    diagnostics: VecDeque<ExtensionDiagnostic>,
}
impl ExtensionHooks {
    pub(crate) fn dispatch(&mut self, event: &AgentEvent, context: &RunContext) {
        let name = extension_event_name(event);
        for ((extension, declared_event), handler) in &mut self.handlers {
            if declared_event == name {
                if let Err(message) = handler(event, context) {
                    if self.diagnostics.len() == MAX_DIAGNOSTICS {
                        self.diagnostics.pop_front();
                    }
                    self.diagnostics.push_back(ExtensionDiagnostic {
                        code: "hook_failed".into(),
                        extension: extension.clone(),
                        event: name.into(),
                        run_id: context.run_id().into(),
                        message,
                    });
                }
            }
        }
    }
}

/// A complete set of host-supplied handlers for a trusted registry.
///
/// Install with `ConversationRuntime::set_extensions` only between runs. This
/// type does not load code, publish provider schemas, or grant permissions.
#[derive(Default)]
pub struct ExtensionRuntime {
    registry: ExtensionRegistry,
    tools: BTreeMap<String, ToolHandler>,
    declared_tools: BTreeSet<String>,
    pub(crate) hooks: ExtensionHooks,
}

impl ExtensionRuntime {
    /// `reserved_tools` must include the host's base tool names. Extension names
    /// are isolated as `ext__<extension>__<tool>` and cannot replace base tools.
    pub fn new(
        registry: ExtensionRegistry,
        reserved_tools: &[&str],
    ) -> Result<Self, ExtensionError> {
        if !registry.specs().is_empty() {
            if let Some(name) = reserved_tools
                .iter()
                .find(|name| name.starts_with(EXTENSION_TOOL_PREFIX))
            {
                return Err(ExtensionError::new(ExtensionErrorCode::ToolConflict, *name));
            }
        }
        let mut declared_tools = BTreeSet::new();
        for spec in registry.specs() {
            for tool in &spec.tools {
                let name = qualified_tool_name(&spec.name, tool);
                if name.len() > 64 {
                    return Err(ExtensionError::new(
                        ExtensionErrorCode::InvalidToolName,
                        name,
                    ));
                }
                if reserved_tools.contains(&name.as_str()) || !declared_tools.insert(name.clone()) {
                    return Err(ExtensionError::new(ExtensionErrorCode::ToolConflict, name));
                }
            }
            for event in &spec.events {
                if !EVENTS.contains(&event.as_str()) {
                    return Err(ExtensionError::new(
                        ExtensionErrorCode::UnsupportedEvent,
                        event,
                    ));
                }
            }
        }
        Ok(Self {
            registry,
            declared_tools,
            ..Self::default()
        })
    }

    pub fn bind_tool(
        &mut self,
        extension: &str,
        tool: &str,
        handler: impl FnMut(&str, &RunContext) -> ToolResult + Send + 'static,
    ) -> Result<(), ExtensionError> {
        let spec = self.spec(extension)?;
        if !spec.tools.iter().any(|name| name == tool) {
            return Err(ExtensionError::new(
                ExtensionErrorCode::UndeclaredTool,
                tool,
            ));
        }
        let name = qualified_tool_name(extension, tool);
        if self.tools.contains_key(&name) {
            return Err(ExtensionError::new(
                ExtensionErrorCode::DuplicateBinding,
                name,
            ));
        }
        self.tools.insert(name, Box::new(handler));
        Ok(())
    }

    pub fn bind_event(
        &mut self,
        extension: &str,
        event: &str,
        handler: impl FnMut(&AgentEvent, &RunContext) -> Result<(), String> + Send + 'static,
    ) -> Result<(), ExtensionError> {
        let spec = self.spec(extension)?;
        if !spec.events.iter().any(|name| name == event) {
            return Err(ExtensionError::new(
                ExtensionErrorCode::UndeclaredEvent,
                event,
            ));
        }
        let key = (extension.to_string(), event.to_string());
        if self.hooks.handlers.contains_key(&key) {
            return Err(ExtensionError::new(
                ExtensionErrorCode::DuplicateBinding,
                event,
            ));
        }
        self.hooks.handlers.insert(key, Box::new(handler));
        Ok(())
    }

    fn spec(&self, name: &str) -> Result<&crate::ExtensionSpec, ExtensionError> {
        self.registry
            .specs()
            .iter()
            .find(|spec| spec.name == name)
            .ok_or_else(|| ExtensionError::new(ExtensionErrorCode::UnknownExtension, name))
    }

    /// Validation is separate from discovery: declarations do not constitute
    /// executable bindings. A failed installation must leave the old set intact.
    pub fn validate_bindings(&self) -> Result<(), ExtensionError> {
        for tool in &self.declared_tools {
            if !self.tools.contains_key(tool) {
                return Err(ExtensionError::new(
                    ExtensionErrorCode::MissingBinding,
                    tool,
                ));
            }
        }
        for spec in self.registry.specs() {
            for event in &spec.events {
                if !self
                    .hooks
                    .handlers
                    .contains_key(&(spec.name.clone(), event.clone()))
                {
                    return Err(ExtensionError::new(
                        ExtensionErrorCode::MissingBinding,
                        event,
                    ));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn owns_namespace(&self, name: &str) -> bool {
        !self.registry.specs().is_empty() && name.starts_with(EXTENSION_TOOL_PREFIX)
    }

    #[must_use]
    pub fn tool_names(&self) -> Vec<&str> {
        self.declared_tools.iter().map(String::as_str).collect()
    }

    pub fn take_diagnostics(&mut self) -> Vec<ExtensionDiagnostic> {
        self.hooks.diagnostics.drain(..).collect()
    }

    fn execute_tool(&mut self, name: &str, input: &str, context: &RunContext) -> ToolResult {
        let started = Instant::now();
        let mut result = if context.is_cancelled() {
            ToolResult::error("extension tool cancelled before execution")
        } else if let Some(handler) = self.tools.get_mut(name) {
            handler(input, context)
        } else {
            let error = ExtensionError::new(ExtensionErrorCode::UndeclaredTool, name);
            ToolResult::error(serde_json::to_string(&error).expect("serializable extension error"))
        };
        result.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if context.is_timed_out() {
            result.timed_out = true;
            result.is_error = true;
        } else if context.is_cancelled() {
            result.cancelled = true;
            result.is_error = true;
        }
        result
    }
}

impl crate::ToolExecutor for ExtensionRuntime {
    fn execute(&mut self, name: &str, input: &str) -> Result<String, crate::ToolError> {
        self.execute_with_context(name, input, &RunContext::detached())
    }

    fn execute_with_context(
        &mut self,
        name: &str,
        input: &str,
        context: &RunContext,
    ) -> Result<String, crate::ToolError> {
        let result = self.execute_tool(name, input, context);
        if result.is_error {
            Err(crate::ToolError::new(result.output))
        } else {
            Ok(result.output)
        }
    }

    fn execute_result_with_context(
        &mut self,
        name: &str,
        input: &str,
        context: &RunContext,
    ) -> ToolResult {
        self.execute_tool(name, input, context)
    }
}

#[must_use]
pub fn qualified_tool_name(extension: &str, tool: &str) -> String {
    format!("{EXTENSION_TOOL_PREFIX}{extension}__{tool}")
}
