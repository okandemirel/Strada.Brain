//! The shapes of Strada.MCP's objects, as this program reads them.

use sb_contracts::agents::tools::tool_interface::ITool;
use std::rc::{Rc, Weak};

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::Task;

use super::super::strada_mcp_router_watch::WatchedEditorRouter;

/// Something a module of the helper threw: `err instanceof Error ? err.message : String(err)`,
/// and the `issues` a zod error carries.
#[derive(Clone, Debug, Default, PartialEq, thiserror::Error)]
#[error("{}", .message.to_string_lossy())]
pub struct McpThrown {
    pub message: JsString,
    pub issues: Option<Value>,
}

impl McpThrown {
    pub fn new(message: impl Into<JsString>) -> Self {
        McpThrown {
            message: message.into(),
            issues: None,
        }
    }
}

impl From<McpThrown> for AppError {
    fn from(thrown: McpThrown) -> Self {
        AppError::new(thrown.message.to_string_lossy())
    }
}

/// `metadata` of a Strada.MCP tool. A field that was left out is `None`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct McpToolMetadata {
    pub category: Option<String>,
    pub requires_bridge: Option<bool>,
    pub required_bridge_methods: Option<Vec<String>>,
    pub required_bridge_capabilities: Option<Vec<String>>,
    pub dangerous: Option<bool>,
    pub read_only: Option<bool>,
    /// Whatever the tool put there; `Undefined` takes the default.
    pub timeout_ms: Value,
    /// `undefined` or `null`, where that is the whole of the tool's metadata.
    pub absent: Option<String>,
}

impl McpToolMetadata {
    pub fn needs_bridge(&self) -> bool {
        self.requires_bridge == Some(true)
    }

    /// What reading this member throws where there is no metadata.
    pub(super) fn reading(&self, member: &str) -> Result<(), McpThrown> {
        self.absent.as_ref().map_or(Ok(()), |nothing| {
            let message = format!("Cannot read properties of {nothing} (reading '{member}')");
            Err(McpThrown::new(message.as_str()))
        })
    }
}

/// What a tool resolves to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct McpToolResult {
    pub content: Value,
    pub is_error: Option<bool>,
    pub execution_time_ms: Option<f64>,
    pub files_affected: Option<Vec<String>>,
}

/// The context a tool is run with: the whole of the caller's, with two members laid over it.
#[derive(Clone)]
pub struct McpCallContext {
    pub base: ToolContext,
    pub unity_bridge_connected: bool,
    pub allowed_paths: Option<Vec<String>>,
}

/// One tool of Strada.MCP.
pub trait McpRawTool {
    fn name(&self) -> String;
    fn description(&self) -> String;
    fn input_schema(&self) -> Object;
    fn metadata(&self) -> McpToolMetadata;
    fn execute(
        &self,
        input: Object,
        context: McpCallContext,
    ) -> Task<Result<McpToolResult, McpThrown>>;
    /// `setToolResolver(resolver)`; `Ok(false)` where the tool has no such method.
    fn set_tool_resolver(&self, resolver: Rc<dyn ToolResolver>) -> Result<bool, McpThrown> {
        let _ = resolver;
        Ok(false)
    }
}

/// `{ get(name) }`, as `batch_execute` is handed it to look its operations up.
///
/// `get` answers at once, and the tool that asks may run in the Node helper. So the helper keeps
/// the tools by name, and hears of every change before it hears of anything after it.
pub trait ToolResolver {
    fn get(&self, name: &str) -> Option<Rc<dyn ITool>>;
    /// The names `get` answers.
    fn names(&self) -> Vec<String>;
    /// Tells `watcher` of each change to come, for as long as it lives.
    fn watch(&self, watcher: Weak<dyn ToolWatcher>);
}

/// Hears that `get(name)` answers something else now. The tool it answered before still lives
/// during the call.
pub trait ToolWatcher {
    fn changed(&self, name: &str);
}

/// The answer of `bridge.getCapabilities`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BridgeCapabilities {
    pub protocol_version: Option<String>,
    pub supported_methods: Option<Vec<String>>,
    pub supported_features: Option<Vec<String>>,
}

/// The client of a bridge.
pub trait BridgeClient {
    /// Whether it has a `request` method.
    fn has_request(&self) -> bool {
        true
    }

    /// What names it where it lives, when it does not live here.
    fn number(&self) -> Option<f64> {
        None
    }

    /// `getCapabilities()`, else `ensureCapabilities()`, else a `bridge.getCapabilities`
    /// request; `None` for a nullish answer.
    fn capabilities(&self) -> Task<Result<Option<BridgeCapabilities>, McpThrown>>;
}

/// A tool or resource with `setBridgeClient`.
pub trait BridgeAware {
    fn set_bridge_client(&self, client: Option<Rc<dyn BridgeClient>>) -> Result<(), McpThrown>;
}

/// A tool with `setEditorRouter`; only ever given `null` from here.
pub trait EditorRouterAware {
    fn clear_editor_router(&self) -> Result<(), McpThrown>;
}

/// Strada.MCP's `BridgeManager`.
pub trait BridgeManager {
    fn on_state_change(&self, listener: Rc<dyn Fn(Value)>);
    fn on_error(&self, listener: Rc<dyn Fn(McpThrown)>);
    fn connect(&self) -> Task<Result<(), McpThrown>>;
    fn destroy(&self) -> Result<(), McpThrown>;
    /// `client`, when it has one.
    fn client(&self) -> Option<Rc<dyn BridgeClient>>;
    /// `isConnected === true`.
    fn is_connected(&self) -> bool;
}

/// `getStatus()` of the editor router.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RouteStatus {
    /// `connected === true`.
    pub connected: bool,
    pub connection_state: Option<String>,
    pub active_port: Option<f64>,
    pub instance_id: Option<String>,
    pub project_name: Option<String>,
    pub project_path: Option<String>,
    pub selection_source: Option<String>,
    pub first_warning: Option<String>,
    pub discovered_count: Option<f64>,
}

/// Strada.MCP's `UnityEditorRouter`.
pub trait EditorRouter: WatchedEditorRouter {
    /// `getStatus({ includeDiscovered: false })`.
    fn get_status(&self) -> Result<RouteStatus, McpThrown>;
    /// `getBridgeClient?.()`, when it has a `request`.
    fn get_bridge_client(&self) -> Option<Rc<dyn BridgeClient>>;
}
