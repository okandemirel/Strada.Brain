//! Stand-ins for what Strada.MCP builds: the objects the runtime is given.

#![allow(dead_code, clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_config::config::config_types::types::strada::StradaDependencyConfig;
use sb_config::config::strada_deps::StradaMcpInstall;
use sb_js::json::Value;
use sb_nodehost::core::strada_mcp_router_watch::{
    ListedEditor, RetargetRequest, WatchedEditorRouter,
};
use sb_nodehost::core::strada_mcp_tool_loader::{
    BootstrapParts, BridgeCapabilities, BridgeClient, BridgeManager, EditorRouter, McpThrown,
    RouteStatus, RuntimeConfig, StradaMcpRuntime,
};
use sb_rt::{Task, start};

pub fn resolved<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

pub fn runtime_config(project_path: &str, auto_connect: bool) -> RuntimeConfig {
    RuntimeConfig {
        strada: StradaDependencyConfig {
            core_repo_url: String::new(),
            modules_repo_url: String::new(),
            mcp_repo_url: String::new(),
            mcp_path: None,
            mcp_allow_project_local: None,
            core_path: None,
            modules_path: None,
            unity_bridge_port: 7691.0,
            unity_bridge_auto_connect: auto_connect,
            unity_bridge_timeout: 5_000.0,
            unity_editor_path: None,
            script_execute_enabled: false,
            reflection_invoke_enabled: false,
            framework_sync: None,
        },
        unity_project_path: project_path.to_owned(),
        read_only_mode: false,
        log_level: "info".to_owned(),
    }
}

pub fn install(path: &str) -> StradaMcpInstall {
    StradaMcpInstall {
        installed: true,
        path: Some(path.to_owned()),
        version: Value::from("9.0.0"),
        source: None,
        refused: None,
    }
}

/// An Editor that can be opened and closed.
#[derive(Default)]
pub struct Editor {
    pub open: Cell<bool>,
    /// What `listEditors()` says; `None` for a router that has no `listEditors`.
    pub listed: RefCell<Option<Vec<ListedEditor>>>,
}

type Listeners = (Rc<dyn Fn()>, Rc<dyn Fn()>);

/// The router as Strada.MCP builds it, over an [`Editor`].
pub struct FakeRouter {
    pub editor: Rc<Editor>,
    connected: Rc<Cell<bool>>,
    /// Every `retarget`, with what it was asked for (`None` from `initialize` or a person's own).
    pub attempts: Rc<RefCell<Vec<Option<RetargetRequest>>>>,
    /// The next `retarget` waits for this.
    pub gate: RefCell<Option<Task<()>>>,
    /// The next `initialize` does nothing.
    pub initialize_does_nothing: Cell<bool>,
    followers: RefCell<Option<Listeners>>,
}

impl FakeRouter {
    pub fn new(editor: Rc<Editor>) -> Rc<Self> {
        Rc::new(FakeRouter {
            editor,
            connected: Rc::default(),
            attempts: Rc::default(),
            gate: RefCell::default(),
            initialize_does_nothing: Cell::new(false),
            followers: RefCell::default(),
        })
    }

    fn open(&self) -> bool {
        match self.editor.listed.borrow().as_ref() {
            Some(listed) => !listed.is_empty(),
            None => self.editor.open.get(),
        }
    }

    fn attempt(&self, request: Option<RetargetRequest>) -> Task<Result<(), McpThrown>> {
        self.attempts.borrow_mut().push(request);
        let gate = self.gate.borrow_mut().take();
        let (open, connected) = (self.open(), self.connected.clone());
        match gate {
            None => {
                connected.set(open);
                resolved(Ok(()))
            }
            Some(gate) => start(async move {
                gate.await;
                connected.set(open);
                Ok(())
            }),
        }
    }

    /// `router.retarget()` as `unity_editor_route` calls it.
    pub async fn retarget(&self) {
        let followers = self.followers.borrow().clone();
        if let Some((_, on_retarget)) = followers {
            on_retarget();
        }
        self.attempt(None).await.unwrap();
    }

    /// `router.disconnect()` as `unity_editor_route` calls it.
    pub fn request_disconnect(&self) {
        let followers = self.followers.borrow().clone();
        if let Some((on_disconnect, _)) = followers {
            on_disconnect();
        }
        self.connected.set(false);
    }
}

impl WatchedEditorRouter for FakeRouter {
    fn initialize(&self) -> Task<Result<(), McpThrown>> {
        if self.initialize_does_nothing.replace(false) {
            return resolved(Ok(()));
        }
        self.attempt(None)
    }

    fn has_retarget(&self) -> bool {
        true
    }

    fn retarget_own(&self, request: RetargetRequest) -> Task<Result<(), McpThrown>> {
        self.attempt(Some(request))
    }

    fn list_editors(&self) -> Option<Result<Vec<ListedEditor>, McpThrown>> {
        self.editor.listed.borrow().clone().map(Ok)
    }

    fn disconnect(&self) -> Result<(), McpThrown> {
        self.request_disconnect();
        Ok(())
    }

    fn destroy(&self) -> Result<(), McpThrown> {
        Ok(())
    }

    fn follow_requests(&self, on_disconnect: Rc<dyn Fn()>, on_retarget: Rc<dyn Fn()>) {
        *self.followers.borrow_mut() = Some((on_disconnect, on_retarget));
    }
}

impl EditorRouter for FakeRouter {
    fn get_status(&self) -> Result<RouteStatus, McpThrown> {
        let connected = self.connected.get() && self.open();
        self.connected.set(connected);
        Ok(RouteStatus {
            connected,
            connection_state: Some(
                if connected {
                    "connected"
                } else {
                    "disconnected"
                }
                .to_owned(),
            ),
            ..RouteStatus::default()
        })
    }

    fn get_bridge_client(&self) -> Option<Rc<dyn BridgeClient>> {
        None
    }
}

/// A bridge client that answers `bridge.getCapabilities` with what it holds.
#[derive(Default)]
pub struct FakeClient(pub RefCell<Option<BridgeCapabilities>>);

impl BridgeClient for FakeClient {
    fn capabilities(&self) -> Task<Result<Option<BridgeCapabilities>, McpThrown>> {
        resolved(Ok(self.0.borrow().clone()))
    }
}

/// A bridge manager whose connection succeeds or fails as told.
#[derive(Default)]
pub struct FakeManager {
    pub connected: Cell<bool>,
    pub client: Rc<FakeClient>,
}

impl BridgeManager for FakeManager {
    fn on_state_change(&self, _listener: Rc<dyn Fn(Value)>) {}

    fn on_error(&self, _listener: Rc<dyn Fn(McpThrown)>) {}

    fn connect(&self) -> Task<Result<(), McpThrown>> {
        self.connected.set(true);
        resolved(Ok(()))
    }

    fn destroy(&self) -> Result<(), McpThrown> {
        Ok(())
    }

    fn client(&self) -> Option<Rc<dyn BridgeClient>> {
        let client: Rc<dyn BridgeClient> = self.client.clone();
        Some(client)
    }

    fn is_connected(&self) -> bool {
        self.connected.get()
    }
}

pub fn runtime_over(
    project_path: &str,
    auto_connect: bool,
    router: Option<Rc<dyn EditorRouter>>,
    manager: Option<Rc<dyn BridgeManager>>,
) -> Rc<StradaMcpRuntime> {
    StradaMcpRuntime::new(
        runtime_config(project_path, auto_connect),
        install("/tmp/harbor/mcp"),
        BootstrapParts::default(),
        router,
        manager,
    )
    .unwrap()
}
