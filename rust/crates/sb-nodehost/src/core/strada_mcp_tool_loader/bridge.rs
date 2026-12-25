//! `StradaMcpRuntime`: the life of the Unity bridge, or of the editor router.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_config::config::strada_deps::StradaMcpInstall;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::json::Value;
use sb_js::{DepthGuard, JsString, template_string, to_lower_case};
use sb_log::{Meta, MetaValue, get_logger_safe};
use sb_rt::{Thrown, TimerHandle, detach, set_timeout, start};

use super::super::strada_mcp_router_watch::{EditorRouterWatch, WatchedEditorRouter};
use super::super::strada_mcp_version_guard::warn_if_strada_mcp_outdated;
use super::availability::Availability;
use super::loader::RuntimeConfig;
use super::path_guard::resolve_allowed_paths;
use super::types::{
    BridgeAware, BridgeCapabilities, BridgeClient, BridgeManager, EditorRouter, EditorRouterAware,
    McpCallContext, McpRawTool, McpThrown,
};

pub(super) const DEFAULT_BRIDGE_UNAVAILABLE_REASON: &str =
    "Requires a live Unity bridge connection.";
/// Slow probe interval while dormant.
const DORMANT_PROBE_INTERVAL_MS: f64 = 60_000.0;
const DORMANT_REASON: &str = "Unity Editor not running. Will auto-connect when available.";

/// `/ECONNREFUSED|connection\s+refused/i`: connection refused means Unity Editor is not running.
fn connection_refused(message: &str) -> bool {
    let lower: String = message.chars().map(|c| c.to_ascii_lowercase()).collect();
    if lower.contains("econnrefused") {
        return true;
    }
    lower.split("connection").skip(1).any(|rest| {
        let trimmed = sb_js::trim_start(rest);
        trimmed != rest && trimmed.starts_with("refused")
    })
}

/// The bootstrap result as `normalizeBootstrapResult` leaves it.
#[derive(Default)]
pub struct BootstrapParts {
    pub tools: Vec<Rc<dyn McpRawTool>>,
    pub resource_count: usize,
    pub prompt_count: usize,
    pub bridge_aware_tools: Vec<Rc<dyn BridgeAware>>,
    pub bridge_aware_resources: Vec<Rc<dyn BridgeAware>>,
    pub editor_router_aware_tools: Vec<Rc<dyn EditorRouterAware>>,
    /// `toolContext.allowedPaths`.
    pub allowed_paths: Option<Vec<String>>,
    /// Told what `toolContext.unityBridgeConnected` becomes; the object is Strada.MCP's too.
    pub context_connected: Option<Rc<dyn Fn(bool)>>,
}

pub(super) struct State {
    pub bridge_manager: Option<Rc<dyn BridgeManager>>,
    pub router: Option<Rc<dyn EditorRouter>>,
    pub bridge_connected: bool,
    pub bridge_state: String,
    pub unavailable_reason: JsString,
    pub active_port: Option<f64>,
    pub active_instance_id: Option<String>,
    pub active_project_name: Option<String>,
    pub selection_source: Option<String>,
    pub discovery_count: f64,
    pub capabilities: Option<BridgeCapabilities>,
    pub last_error: Option<JsString>,
}

/// What the registered tools are known by.
#[derive(Default)]
pub(super) struct Registered {
    pub tools: Vec<String>,
    pub bridge_tools: Vec<String>,
    /// Name, required bridge methods, required bridge capabilities.
    pub requirements: Vec<(String, Vec<String>, Vec<String>)>,
    pub metadata_map: Option<super::availability::MetadataMap>,
    /// Last logged set of unavailable tools, to log only on change.
    pub last_signature: String,
}

pub struct StradaMcpRuntime {
    pub(super) config: RuntimeConfig,
    pub(super) source: StradaMcpInstall,
    pub(super) parts: BootstrapParts,
    pub(super) bridge_configured: bool,
    pub(super) state: RefCell<State>,
    pub(super) registered: RefCell<Registered>,
    router_watch: RefCell<Option<EditorRouterWatch>>,
    reconnect_timer: RefCell<Option<TimerHandle>>,
    reconnect_attempt: Cell<f64>,
    lazy_reconnect_in_progress: Cell<bool>,
}

fn error_meta(message: &JsString, source: &StradaMcpInstall) -> Meta {
    [
        ("error", MetaValue::Data(Value::String(message.clone()))),
        (
            "sourcePath",
            MetaValue::Data(source.path.as_deref().map_or(Value::Null, Value::from)),
        ),
    ]
    .into_iter()
    .collect()
}

fn warn(message: &str, meta: Meta) {
    let _ = get_logger_safe().warn(message, Some(meta));
}

fn info(message: &str, meta: Option<Meta>) {
    let _ = get_logger_safe().info(message, meta);
}

fn debug(message: &str, meta: Meta) {
    let _ = get_logger_safe().debug(message, Some(meta));
}

/// What a timer's `async` callback rejected with.
fn uncaught(thrown: McpThrown) -> Thrown {
    Thrown(thrown.message.to_string_lossy())
}

fn one(key: &str, value: impl Into<Value>) -> Meta {
    [(key, MetaValue::Data(value.into()))].into_iter().collect()
}

impl StradaMcpRuntime {
    pub fn new(
        config: RuntimeConfig,
        source: StradaMcpInstall,
        parts: BootstrapParts,
        router: Option<Rc<dyn EditorRouter>>,
        bridge_manager: Option<Rc<dyn BridgeManager>>,
    ) -> Result<Rc<Self>, McpThrown> {
        let bridge_configured = config.strada.unity_bridge_auto_connect;
        let runtime = Rc::new(StradaMcpRuntime {
            config,
            source,
            parts,
            bridge_configured,
            state: RefCell::new(State {
                bridge_manager,
                router,
                bridge_connected: false,
                bridge_state: "disconnected".to_owned(),
                unavailable_reason: DEFAULT_BRIDGE_UNAVAILABLE_REASON.into(),
                active_port: None,
                active_instance_id: None,
                active_project_name: None,
                selection_source: None,
                discovery_count: 0.0,
                capabilities: None,
                last_error: None,
            }),
            registered: RefCell::default(),
            router_watch: RefCell::default(),
            reconnect_timer: RefCell::default(),
            reconnect_attempt: Cell::new(0.0),
            lazy_reconnect_in_progress: Cell::new(false),
        });
        let initial = runtime.initial_bridge_reason();
        runtime.sync_bridge_state(
            false,
            if bridge_configured {
                "disconnected"
            } else {
                "disabled"
            },
            Some(initial.into()),
        )?;
        warn_if_strada_mcp_outdated(&runtime.source.version, runtime.source.path.as_deref());
        Ok(runtime)
    }

    pub fn source(&self) -> &StradaMcpInstall {
        &self.source
    }

    pub fn tools(&self) -> &[Rc<dyn McpRawTool>] {
        &self.parts.tools
    }

    pub(super) fn router(&self) -> Option<Rc<dyn EditorRouter>> {
        self.state.borrow().router.clone()
    }

    fn manager(&self) -> Option<Rc<dyn BridgeManager>> {
        self.state.borrow().bridge_manager.clone()
    }

    fn connected(&self) -> bool {
        self.state.borrow().bridge_connected
    }

    fn set_last_error(&self, message: &JsString) {
        self.state.borrow_mut().last_error = Some(message.clone());
    }

    pub async fn start(self: Rc<Self>) -> Result<(), McpThrown> {
        if let Some(router) = self.router() {
            if let Err(error) = router.initialize().await {
                self.set_last_error(&error.message);
                self.sync_bridge_state(false, "error", Some(error.message.clone()))?;
                warn(
                    "Failed to initialize Strada.MCP Unity editor router",
                    error_meta(&error.message, &self.source),
                );
            }
            self.refresh_integration_state()?;
            start(self.clone().refresh_bridge_capabilities()).await;
            if self.bridge_configured {
                let weak = Rc::downgrade(&self);
                let watched: Rc<dyn WatchedEditorRouter> = router;
                let watch = EditorRouterWatch::new(
                    watched,
                    self.config.unity_project_path.clone(),
                    Rc::new(move || {
                        let Some(runtime) = weak.upgrade() else {
                            return Ok(false);
                        };
                        runtime.refresh_integration_state()?;
                        Ok(runtime.connected())
                    }),
                );
                watch.start(DORMANT_PROBE_INTERVAL_MS);
                *self.router_watch.borrow_mut() = Some(watch);
            }
            return Ok(());
        }

        let Some(manager) = self.manager() else {
            return Ok(());
        };
        let weak = Rc::downgrade(&self);
        manager.on_state_change(Rc::new(move |state| {
            let Some(runtime) = weak.upgrade() else {
                return;
            };
            let normalized = match &state {
                Value::Undefined | Value::Null => "unknown".to_owned(),
                other => template_string(other, &mut DepthGuard::new(256))
                    .unwrap_or_else(|_| "[object Object]".to_owned()),
            };
            let connected = to_lower_case(&normalized) == "connected"
                || runtime.manager().is_some_and(|m| m.is_connected());
            if connected {
                runtime.reconnect_attempt.set(0.0);
                runtime.clear_reconnect_timer();
            }
            let reason = (!connected).then(|| runtime.reason_for_state(&normalized));
            // What a tool throws here reached the manager that called; this side of the pipe cannot.
            let _ = runtime.sync_bridge_state(connected, &normalized, reason);
        }));
        let weak = Rc::downgrade(&self);
        manager.on_error(Rc::new(move |error| {
            let Some(runtime) = weak.upgrade() else {
                return;
            };
            runtime.set_last_error(&error.message);
            if runtime
                .sync_bridge_state(false, "error", Some(error.message.clone()))
                .is_err()
            {
                return;
            }
            warn(
                "Strada.MCP Unity bridge error",
                error_meta(&error.message, &runtime.source),
            );
        }));

        if !self.bridge_configured {
            return Ok(());
        }

        self.sync_bridge_state(
            false,
            "connecting",
            Some("Connecting to the Unity bridge.".into()),
        )?;
        match manager.connect().await {
            Ok(()) => {
                start(self.clone().refresh_bridge_capabilities()).await;
                self.reconnect_attempt.set(0.0);
                self.clear_reconnect_timer();
            }
            Err(error) => {
                self.set_last_error(&error.message);
                self.sync_bridge_state(false, "error", Some(error.message.clone()))?;
                warn(
                    "Failed to connect Strada.MCP Unity bridge",
                    error_meta(&error.message, &self.source),
                );
                self.schedule_reconnect(Some(&error.message))?;
            }
        }
        Ok(())
    }

    fn schedule_reconnect(self: &Rc<Self>, last_error: Option<&JsString>) -> Result<(), McpThrown> {
        if !self.bridge_configured || self.manager().is_none() || self.connected() {
            return Ok(());
        }
        // Unity Editor not running: a slow probe instead of aggressive retry.
        if last_error.is_some_and(|e| !e.is_empty() && connection_refused(&e.to_string_lossy())) {
            info(
                "Unity Editor not running — switching to slow probe (60s interval).",
                Some(one(
                    "port",
                    self.source.path.as_deref().map_or(Value::Null, Value::from),
                )),
            );
            self.sync_bridge_state(false, "dormant", Some(DORMANT_REASON.into()))?;
            self.schedule_dormant_probe();
            return Ok(());
        }
        self.clear_reconnect_timer();
        const BASE_DELAY_MS: f64 = 15_000.0;
        const MAX_DELAY_MS: f64 = 5.0 * 60_000.0;
        let attempt = self.reconnect_attempt.get() + 1.0;
        self.reconnect_attempt.set(attempt);
        let delay = (BASE_DELAY_MS * 2.0_f64.powf(attempt - 1.0)).min(MAX_DELAY_MS);
        let runtime = self.clone();
        let timer = set_timeout(delay, move || {
            detach("strada-mcp-reconnect", async move {
                runtime.reconnect(attempt).await.map_err(uncaught)
            });
        });
        *self.reconnect_timer.borrow_mut() = Some(timer);
        Ok(())
    }

    async fn reconnect(self: Rc<Self>, attempt: f64) -> Result<(), McpThrown> {
        self.reconnect_timer.borrow_mut().take();
        let Some(manager) = self.manager().filter(|_| !self.connected()) else {
            return Ok(());
        };
        info(
            "Attempting Unity bridge reconnect",
            Some(one("attempt", attempt)),
        );
        self.sync_bridge_state(
            false,
            "connecting",
            Some("Reconnecting to the Unity bridge.".into()),
        )?;
        match manager.connect().await {
            Ok(()) => {
                start(self.clone().refresh_bridge_capabilities()).await;
                self.reconnect_attempt.set(0.0);
                info("Unity bridge reconnected successfully", None);
            }
            Err(error) => {
                self.set_last_error(&error.message);
                self.sync_bridge_state(false, "error", Some(error.message.clone()))?;
                let mut meta = one("error", Value::String(error.message.clone()));
                meta.insert("attempt", MetaValue::Data(attempt.into()));
                debug("Unity bridge reconnect failed", meta);
                self.schedule_reconnect(Some(&error.message))?;
            }
        }
        Ok(())
    }

    /// Slow periodic probe while dormant: connects when Unity becomes available.
    fn schedule_dormant_probe(self: &Rc<Self>) {
        self.clear_reconnect_timer();
        let runtime = self.clone();
        let timer = set_timeout(DORMANT_PROBE_INTERVAL_MS, move || {
            detach("strada-mcp-dormant-probe", async move {
                runtime.dormant_probe().await.map_err(uncaught)
            });
        });
        *self.reconnect_timer.borrow_mut() = Some(timer);
    }

    async fn dormant_probe(self: Rc<Self>) -> Result<(), McpThrown> {
        self.reconnect_timer.borrow_mut().take();
        let Some(manager) = self.manager().filter(|_| !self.connected()) else {
            return Ok(());
        };
        match manager.connect().await {
            Ok(()) => {
                start(self.clone().refresh_bridge_capabilities()).await;
                self.reconnect_attempt.set(0.0);
                info("Unity bridge connected (dormant probe succeeded)", None);
            }
            Err(error) => {
                debug(
                    "Unity bridge dormant probe — still waiting",
                    one("error", Value::String(error.message)),
                );
                self.sync_bridge_state(false, "dormant", Some(DORMANT_REASON.into()))?;
                self.schedule_dormant_probe();
            }
        }
        Ok(())
    }

    /// On-demand reconnect attempt for bridge-dependent tool calls.
    pub async fn try_lazy_reconnect(self: Rc<Self>, asked: bool) -> Result<bool, McpThrown> {
        let watch = self.router_watch.borrow().clone();
        if let Some(watch) = watch {
            watch.check(asked).await?;
            self.refresh_integration_state()?;
            start(self.clone().refresh_bridge_capabilities()).await;
            return Ok(self.connected());
        }
        let manager = self.manager();
        let Some(manager) = manager.filter(|_| {
            self.state.borrow().bridge_state == "dormant"
                && !self.connected()
                && !self.lazy_reconnect_in_progress.get()
        }) else {
            return Ok(self.connected());
        };
        self.lazy_reconnect_in_progress.set(true);
        info("Attempting on-demand bridge reconnect", None);
        let tried = async {
            self.sync_bridge_state(
                false,
                "connecting",
                Some("Reconnecting on demand...".into()),
            )?;
            manager.connect().await
        }
        .await;
        let connected = match tried {
            Ok(()) => {
                start(self.clone().refresh_bridge_capabilities()).await;
                self.reconnect_attempt.set(0.0);
                self.clear_reconnect_timer();
                info("On-demand bridge reconnect succeeded", None);
                Ok(true)
            }
            Err(error) => self
                .sync_bridge_state(false, "dormant", Some(DORMANT_REASON.into()))
                .map(|()| {
                    debug(
                        "On-demand bridge reconnect failed",
                        one("error", Value::String(error.message)),
                    );
                    self.schedule_dormant_probe();
                    false
                }),
        };
        self.lazy_reconnect_in_progress.set(false);
        connected
    }

    pub fn is_dormant(&self) -> bool {
        self.state.borrow().bridge_state == "dormant"
    }

    fn clear_reconnect_timer(&self) {
        if let Some(timer) = self.reconnect_timer.borrow_mut().take() {
            timer.clear();
        }
    }

    pub fn shutdown(&self) -> Result<(), McpThrown> {
        self.reconnect_attempt.set(0.0);
        self.clear_reconnect_timer();
        if let Some(watch) = self.router_watch.borrow().clone() {
            watch.stop();
        }
        for tool in &self.parts.bridge_aware_tools {
            tool.set_bridge_client(None)?;
        }
        for resource in &self.parts.bridge_aware_resources {
            resource.set_bridge_client(None)?;
        }
        for tool in &self.parts.editor_router_aware_tools {
            tool.clear_editor_router()?;
        }
        if let Some(connected) = &self.parts.context_connected {
            connected(false);
        }
        if let Some(router) = self.router() {
            router.destroy()?;
        }
        self.state.borrow_mut().router = None;
        if let Some(manager) = self.manager() {
            manager.destroy()?;
        }
        self.state.borrow_mut().bridge_manager = None;
        Ok(())
    }

    pub fn refresh_integration_state(self: &Rc<Self>) -> Result<(), McpThrown> {
        let Some(router) = self.router() else {
            return Ok(());
        };
        let status = router.get_status()?;
        let connected = status.connected;
        {
            let mut state = self.state.borrow_mut();
            state.active_port = status.active_port;
            state.active_instance_id = status.instance_id;
            state.active_project_name = status.project_name;
            state.selection_source = status.selection_source;
            state.discovery_count = status.discovered_count.unwrap_or(0.0);
        }
        let connection_state = status.connection_state.unwrap_or_else(|| {
            if connected {
                "connected"
            } else {
                "disconnected"
            }
            .to_owned()
        });
        let reason = (!connected).then(|| {
            status
                .first_warning
                .as_deref()
                .unwrap_or(DEFAULT_BRIDGE_UNAVAILABLE_REASON)
                .into()
        });
        self.sync_bridge_state(connected, &connection_state, reason)?;
        if connected {
            drop(start(self.clone().refresh_bridge_capabilities()));
        }
        Ok(())
    }

    pub fn create_tool_execution_context(&self, context: ToolContext) -> McpCallContext {
        McpCallContext {
            unity_bridge_connected: self.connected(),
            // `userAuthorizedPaths` is deliberately not folded in: `allowedPaths` also gates
            // write and delete.
            allowed_paths: resolve_allowed_paths(
                self.parts.allowed_paths.as_deref(),
                &context.project_path,
            ),
            // The whole context, not a copy of the fields Strada.MCP declares.
            base: context,
        }
    }

    /// The project the connected Editor has open.
    pub fn editor_project_path(&self) -> Result<String, McpThrown> {
        let status = match self.router() {
            Some(router) => Some(router.get_status()?),
            None => None,
        };
        Ok(status
            .and_then(|s| s.project_path)
            .unwrap_or_else(|| self.config.unity_project_path.clone()))
    }

    fn initial_bridge_reason(&self) -> &'static str {
        let state = self.state.borrow();
        if state.router.is_some() {
            if !self.bridge_configured {
                return "UNITY_BRIDGE_AUTO_CONNECT=false. Unity editor routing is available, but live bridge tools stay unavailable until you connect to an editor.";
            }
            return DEFAULT_BRIDGE_UNAVAILABLE_REASON;
        }
        if state.bridge_manager.is_none() {
            return "Strada.MCP bridge manager is not available in this installation.";
        }
        if !self.bridge_configured {
            return "UNITY_BRIDGE_AUTO_CONNECT=false. Bridge-only Unity tools stay unavailable until a bridge is attached.";
        }
        DEFAULT_BRIDGE_UNAVAILABLE_REASON
    }

    fn reason_for_state(&self, state: &str) -> JsString {
        match to_lower_case(state).as_str() {
            "connecting" => "Connecting to the Unity bridge.".into(),
            "disconnected" => DEFAULT_BRIDGE_UNAVAILABLE_REASON.into(),
            "error" => self
                .state
                .borrow()
                .last_error
                .clone()
                .unwrap_or_else(|| "Unity bridge reported an error.".into()),
            _ => format!("Unity bridge state: {state}.").as_str().into(),
        }
    }

    pub(super) fn sync_bridge_state(
        &self,
        connected: bool,
        state_name: &str,
        reason: Option<JsString>,
    ) -> Result<(), McpThrown> {
        {
            let mut state = self.state.borrow_mut();
            state.bridge_connected = connected;
            state.bridge_state = state_name.to_owned();
            state.unavailable_reason = if connected {
                JsString::new()
            } else {
                reason.unwrap_or_else(|| DEFAULT_BRIDGE_UNAVAILABLE_REASON.into())
            };
            if !connected {
                state.capabilities = None;
            }
        }
        if let Some(sink) = &self.parts.context_connected {
            sink(connected);
        }
        if self.router().is_none() {
            let client = self
                .manager()
                .filter(|_| connected)
                .and_then(|m| m.client());
            for tool in &self.parts.bridge_aware_tools {
                tool.set_bridge_client(client.clone())?;
            }
            for resource in &self.parts.bridge_aware_resources {
                resource.set_bridge_client(client.clone())?;
            }
        }
        self.sync_all_tool_metadata();
        Ok(())
    }

    fn active_bridge_client(&self) -> Option<Rc<dyn BridgeClient>> {
        if let Some(client) = self
            .router()
            .and_then(|r| r.get_bridge_client())
            .filter(|c| c.has_request())
        {
            return Some(client);
        }
        self.manager()
            .and_then(|m| m.client())
            .filter(|c| c.has_request())
    }

    pub(super) async fn refresh_bridge_capabilities(self: Rc<Self>) {
        if !self.connected() {
            self.state.borrow_mut().capabilities = None;
            self.sync_all_tool_metadata();
            return;
        }
        let Some(client) = self.active_bridge_client() else {
            return;
        };
        match client.capabilities().await {
            Ok(capabilities) => {
                self.state.borrow_mut().capabilities = capabilities;
                self.sync_all_tool_metadata();
            }
            Err(error) => {
                self.set_last_error(&error.message);
                debug(
                    "Failed to refresh Strada.MCP bridge capabilities",
                    error_meta(&error.message, &self.source),
                );
            }
        }
    }

    pub(super) fn availability_of(
        &self,
        methods: Option<&[String]>,
        capabilities: Option<&[String]>,
    ) -> Availability {
        let state = self.state.borrow();
        if !state.bridge_connected {
            return Availability::no(state.unavailable_reason.clone());
        }
        let supported = |list: Option<&Vec<String>>| list.cloned().unwrap_or_default();
        let supported_methods = supported(
            state
                .capabilities
                .as_ref()
                .and_then(|c| c.supported_methods.as_ref()),
        );
        let supported_features = supported(
            state
                .capabilities
                .as_ref()
                .and_then(|c| c.supported_features.as_ref()),
        );
        for (wanted, have, verb) in [
            (methods, supported_methods, "expose"),
            (capabilities, supported_features, "advertise"),
        ] {
            let Some(wanted) = wanted.filter(|w| !w.is_empty() && !have.is_empty()) else {
                continue;
            };
            let missing: Vec<&str> = wanted
                .iter()
                .filter(|w| !have.contains(w))
                .map(String::as_str)
                .collect();
            if !missing.is_empty() {
                return Availability::no(
                    format!(
                        "Unity bridge is connected, but the active editor does not {verb}: {}",
                        missing.join(", ")
                    )
                    .as_str()
                    .into(),
                );
            }
        }
        Availability::yes()
    }
}
