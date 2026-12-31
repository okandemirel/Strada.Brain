//! Strada.MCP's objects as the helper holds them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::{Meta, MetaValue, get_logger_safe};
use sb_net::net::Thrown;
use sb_rt::{AbortReason, Task, start};

use super::brain::BrainTools;
use super::client::{Helper, LOST_MESSAGE};
use crate::core::strada_mcp_router_watch::{ListedEditor, RetargetRequest, WatchedEditorRouter};
use crate::core::strada_mcp_tool_loader::{
    BootstrapParts, Bootstrapped, BridgeAware, BridgeCapabilities, BridgeClient, BridgeManager,
    Built, EditorRouter, EditorRouterAware, ImportedStradaMcp, McpCallContext, McpRawTool,
    McpThrown, McpToolMetadata, McpToolResult, RouteStatus, StradaModules, ToolResolver,
    module_candidates,
};

type Reply<T> = Result<T, McpThrown>;

/// A log line a module wrote through the logger it was given.
pub(super) fn log(frame: &Object) {
    let text = |key: &str| {
        frame
            .get(key)
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_else(JsString::new)
    };
    let meta: Option<Meta> = match frame.get("meta") {
        Some(Value::Object(meta)) => Some(
            meta.iter()
                .map(|(k, v)| (k.clone(), MetaValue::Data(v.clone())))
                .collect(),
        ),
        _ => None,
    };
    let logger = get_logger_safe();
    let message = text("message");
    let _ = match text("level").to_string_lossy().as_str() {
        "debug" => logger.debug(message, meta),
        "info" => logger.info(message, meta),
        "warn" => logger.warn(message, meta),
        _ => logger.error(message, meta),
    };
}

pub(super) fn args<const N: usize>(members: [(&str, Value); N]) -> Value {
    let mut out = Object::new();
    for (key, value) in members {
        out.insert(key, value);
    }
    Value::from(out)
}

/// An order to an object of a lost helper: there is no such object any more, and the next helper
/// is given the state it was to have.
pub(super) fn done(reply: Reply<Value>) -> Reply<()> {
    match reply {
        Err(error) if error.message.to_string_lossy() != LOST_MESSAGE => Err(error),
        _ => Ok(()),
    }
}

pub(super) fn string_of(object: &Object, key: &str) -> Option<String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

pub(super) fn strings_of(value: Option<&Value>) -> Option<Vec<String>> {
    match value {
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .filter_map(|v| v.as_str().map(JsString::to_string_lossy))
                .collect(),
        ),
        _ => None,
    }
}

fn number_of(object: &Object, key: &str) -> Option<f64> {
    object.get(key).and_then(Value::as_number)
}

fn object_of(value: Value) -> Object {
    let mut value = value;
    match &mut value {
        Value::Object(object) => std::mem::take(object),
        _ => Object::new(),
    }
}

/// `then(map)` on the helper's answer, one tick apart from it as the original's `await` is.
fn mapped<T: Clone + 'static>(
    reply: Task<Result<Value, McpThrown>>,
    map: impl FnOnce(Value) -> T + 'static,
) -> Task<Reply<T>> {
    let out: Task<Reply<T>> = Task::pending();
    let settle = out.clone();
    let mut map = Some(map);
    reply.react(move |result| {
        let result = result.clone();
        if let Some(map) = map.take() {
            settle.settle(result.map(map));
        }
    });
    out
}

/// The members of a tool context that are data, and whether a signal comes with it.
fn context_members(
    context: &ToolContext,
    connected: Option<bool>,
    allowed: Option<&[String]>,
) -> Object {
    let mut out = Object::new();
    let mut text = |key: &str, value: Option<&str>| {
        if let Some(value) = value {
            out.insert(key, value);
        }
    };
    text("projectPath", Some(&context.project_path));
    text("sourceProjectPath", context.source_project_path.as_deref());
    text("workingDirectory", Some(&context.working_directory));
    text("userId", context.user_id.as_deref());
    text("recallUserId", context.recall_user_id.as_deref());
    text("chatId", context.chat_id.as_deref());
    text("sessionId", context.session_id.as_deref());
    out.insert("readOnly", context.read_only);
    if let Some(paths) = &context.user_authorized_paths {
        out.insert("userAuthorizedPaths", paths_value(paths));
    }
    if let Some(connected) = connected {
        out.insert("unityBridgeConnected", connected);
    }
    if let Some(allowed) = allowed {
        out.insert("allowedPaths", paths_value(allowed));
    }
    out
}

pub(super) fn paths_value(paths: &[String]) -> Value {
    Value::from(
        paths
            .iter()
            .map(|p| Value::from(p.as_str()))
            .collect::<Vec<_>>(),
    )
}

/// The context a plugin tool is run with.
pub(super) fn execute_members(context: &ToolContext) -> Object {
    context_members(context, None, None)
}

/// `signal.reason` for the helper's own signal; nothing for `abort()` without one.
fn reason_value(reason: &AbortReason) -> Value {
    match reason {
        AbortReason::Aborted => Value::Undefined,
        AbortReason::TimedOut => args([("timedOut", true.into())]),
        AbortReason::Other(message) => args([("error", (&**message).into())]),
        AbortReason::Cancelled(_) => match Thrown::from_reason(reason) {
            Thrown::Value(value) => args([("value", value)]),
            _ => Value::Undefined,
        },
    }
}

/// What a tool call hands over: the input, and the context's data.
pub(super) fn handed(input: impl Into<Value>, members: Object) -> Object {
    let mut given = Object::new();
    given.insert("input", input);
    given.insert("context", members);
    given
}

/// Sends one tool call, and carries the caller's abort to it.
pub(super) fn execute_in_helper(
    helper: &Helper,
    op: &str,
    handle: u64,
    index: usize,
    given: Object,
    context: &ToolContext,
) -> Task<Result<Value, McpThrown>> {
    let mut frame = given;
    frame.insert("handle", handle as f64);
    frame.insert("index", index as f64);
    let signal = context.signal.clone();
    frame.insert("hasSignal", signal.is_some());
    frame.insert(
        "aborted",
        signal.as_ref().is_some_and(sb_rt::AbortSignal::aborted),
    );
    if let Some(reason) = signal.as_ref().and_then(sb_rt::AbortSignal::reason) {
        frame.insert("reason", reason_value(&reason));
    }
    let call = helper.next_id();
    let reply = helper.call_async(op, Value::from(frame));
    if let Some(signal) = signal.filter(|s| !s.aborted() && !reply.is_settled()) {
        let peer = helper.clone();
        let listener = signal.add_listener(move |reason| {
            let members = [
                ("call", (call as f64).into()),
                ("reason", reason_value(reason)),
            ];
            peer.notify("abort", args(members));
            Ok(())
        });
        let done = signal.clone();
        reply.react(move |_| {
            done.remove_listener(listener);
        });
    }
    reply
}

struct Tool {
    helper: Helper,
    handle: u64,
    index: usize,
    name: String,
    description: String,
    input_schema: Object,
    metadata: McpToolMetadata,
    /// It has a `setToolResolver`.
    resolves: bool,
    /// The registry's tools, once it has been given them.
    brain: RefCell<Option<Rc<BrainTools>>>,
}

impl McpRawTool for Tool {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        self.description.clone()
    }

    fn input_schema(&self) -> Object {
        self.input_schema.clone()
    }

    fn metadata(&self) -> McpToolMetadata {
        self.metadata.clone()
    }

    fn execute(&self, input: Object, context: McpCallContext) -> Task<Reply<McpToolResult>> {
        let members = context_members(
            &context.base,
            Some(context.unity_bridge_connected),
            context.allowed_paths.as_deref(),
        );
        let call = self.helper.next_id();
        let brain = self.brain.borrow().clone();
        if let Some(brain) = &brain {
            brain.enter(call, &context.base);
        }
        let reply = execute_in_helper(
            &self.helper,
            "execute",
            self.handle,
            self.index,
            handed(input, members),
            &context.base,
        );
        if let Some(brain) = brain {
            reply.react(move |_| brain.leave(call));
        }
        mapped(reply, |value| {
            let mut value = object_of(value);
            McpToolResult {
                is_error: value.get("isError").and_then(Value::as_bool),
                execution_time_ms: number_of(&value, "executionTimeMs"),
                files_affected: strings_of(value.get("filesAffected")),
                content: value.remove("content").unwrap_or(Value::Undefined),
            }
        })
    }

    fn set_tool_resolver(&self, resolver: Rc<dyn ToolResolver>) -> Reply<bool> {
        if self.resolves {
            let brain = BrainTools::give(&self.helper, self.handle, self.index, resolver)?;
            self.brain.replace(Some(brain));
        }
        Ok(self.resolves)
    }
}

struct Aware {
    helper: Helper,
    handle: u64,
    list: &'static str,
    index: usize,
}

impl BridgeAware for Aware {
    fn set_bridge_client(&self, client: Option<Rc<dyn BridgeClient>>) -> Reply<()> {
        let members = args([
            ("handle", (self.handle as f64).into()),
            ("list", self.list.into()),
            ("index", (self.index as f64).into()),
            (
                "client",
                client.map_or(Value::Null, |c| c.number().unwrap_or_default().into()),
            ),
        ]);
        let key = format!("client:{}:{}:{}", self.handle, self.list, self.index);
        done(self.helper.call_setup(Some(&key), "bridgeClient", members))
    }
}

struct RouterAware {
    helper: Helper,
    handle: u64,
    index: usize,
}

impl EditorRouterAware for RouterAware {
    fn clear_editor_router(&self) -> Reply<()> {
        let members = args([
            ("handle", (self.handle as f64).into()),
            ("index", (self.index as f64).into()),
        ]);
        done(self.helper.call_setup(None, "clearRouter", members))
    }
}

struct Client {
    helper: Helper,
    handle: u64,
    source: &'static str,
    /// What the helper knows a manager's client by.
    number: f64,
    request: bool,
}

impl BridgeClient for Client {
    fn has_request(&self) -> bool {
        self.request
    }

    fn number(&self) -> Option<f64> {
        Some(self.number)
    }

    fn capabilities(&self) -> Task<Reply<Option<BridgeCapabilities>>> {
        let members = args([
            ("handle", (self.handle as f64).into()),
            ("source", self.source.into()),
            ("client", self.number.into()),
        ]);
        mapped(self.helper.call_async("capabilities", members), |value| {
            let Value::Object(value) = &value else {
                return None;
            };
            Some(BridgeCapabilities {
                protocol_version: string_of(value, "protocolVersion"),
                supported_methods: strings_of(value.get("supportedMethods")),
                supported_features: strings_of(value.get("supportedFeatures")),
            })
        })
    }
}

struct Manager {
    helper: Helper,
    handle: u64,
    /// The manager as it was when it said what its listener is handling.
    seen: Rc<RefCell<Option<Object>>>,
    destroyed: Rc<Cell<bool>>,
}

impl Manager {
    fn handle_args(&self) -> Value {
        args([("handle", (self.handle as f64).into())])
    }

    fn state(&self) -> Object {
        if let Some(seen) = self.seen.borrow().clone() {
            return seen;
        }
        self.helper
            .call("managerState", self.handle_args())
            .map(object_of)
            .unwrap_or_default()
    }

    fn listen(&self) {
        let _ = self.helper.call_setup(
            Some(&format!("listen:{}", self.handle)),
            "managerListen",
            self.handle_args(),
        );
    }
}

impl BridgeManager for Manager {
    fn on_state_change(&self, listener: Rc<dyn Fn(Value)>) {
        let seen = self.seen.clone();
        self.helper.listen(
            "bridge.state",
            self.handle,
            Rc::new(move |frame| {
                let state = frame.get("state").cloned().unwrap_or(Value::Undefined);
                let manager = frame.get("manager").and_then(Value::as_object).cloned();
                let outer = seen.replace(manager);
                listener(state);
                seen.replace(outer);
            }),
        );
        self.listen();
    }

    fn on_error(&self, listener: Rc<dyn Fn(McpThrown)>) {
        // `listen` has subscribed both events.
        self.helper.listen(
            "bridge.error",
            self.handle,
            Rc::new(move |frame| {
                let message = frame
                    .get("error")
                    .and_then(Value::as_object)
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .cloned()
                    .unwrap_or_else(JsString::new);
                listener(McpThrown::new(message));
            }),
        );
    }

    fn connect(&self) -> Task<Reply<()>> {
        let (helper, handle) = (self.helper.clone(), self.handle);
        let destroyed = self.destroyed.clone();
        let reply = self.helper.call_async("managerConnect", self.handle_args());
        reply.react(move |reply| {
            helper.keep_connected(handle, reply.is_ok() && !destroyed.get());
        });
        mapped(reply, |_| ())
    }

    fn destroy(&self) -> Reply<()> {
        self.destroyed.set(true);
        self.helper.keep_connected(self.handle, false);
        done(self.helper.call("managerDestroy", self.handle_args()))
    }

    fn client(&self) -> Option<Rc<dyn BridgeClient>> {
        let state = self.state();
        let number = state.get("client").and_then(Value::as_number)?;
        Some(Rc::new(Client {
            helper: self.helper.clone(),
            handle: self.handle,
            source: "manager",
            number,
            request: state.get("request").and_then(Value::as_bool) == Some(true),
        }))
    }

    fn is_connected(&self) -> bool {
        self.state().get("isConnected").and_then(Value::as_bool) == Some(true)
    }
}

struct Router {
    helper: Helper,
    handle: u64,
    has_retarget: bool,
    has_list_editors: bool,
}

impl Router {
    fn handle_args(&self) -> Value {
        args([("handle", (self.handle as f64).into())])
    }
}

impl WatchedEditorRouter for Router {
    fn initialize(&self) -> Task<Reply<()>> {
        mapped(
            self.helper
                .call_async("routerInitialize", self.handle_args()),
            |_| (),
        )
    }

    fn has_retarget(&self) -> bool {
        self.has_retarget
    }

    fn retarget_own(&self, request: RetargetRequest) -> Task<Reply<()>> {
        let mut target = Object::new();
        target.insert("projectPath", request.project_path.as_str());
        if let Some(id) = &request.instance_id {
            target.insert("instanceId", id.as_str());
        }
        let members = args([
            ("handle", (self.handle as f64).into()),
            ("request", target.into()),
        ]);
        mapped(self.helper.call_async("routerRetarget", members), |_| ())
    }

    fn list_editors(&self) -> Option<Reply<Vec<ListedEditor>>> {
        if !self.has_list_editors {
            return None;
        }
        Some(
            self.helper
                .call("routerEditors", self.handle_args())
                .map(|value| {
                    let items = value.as_array().map(<[Value]>::to_vec).unwrap_or_default();
                    items
                        .into_iter()
                        .map(|item| {
                            let item = object_of(item);
                            ListedEditor {
                                instance_id: string_of(&item, "instanceId"),
                                project_path: string_of(&item, "projectPath").unwrap_or_default(),
                                no_path: string_of(&item, "noPath"),
                            }
                        })
                        .collect()
                }),
        )
    }

    fn disconnect(&self) -> Reply<()> {
        self.helper
            .call("routerDisconnect", self.handle_args())
            .map(|_| ())
    }

    fn destroy(&self) -> Reply<()> {
        done(self.helper.call("routerDestroy", self.handle_args()))
    }

    fn follow_requests(&self, on_disconnect: Rc<dyn Fn()>, on_retarget: Rc<dyn Fn()>) {
        self.helper.listen(
            "router.disconnect",
            self.handle,
            Rc::new(move |_| on_disconnect()),
        );
        self.helper.listen(
            "router.retarget",
            self.handle,
            Rc::new(move |_| on_retarget()),
        );
        let _ = self.helper.call_setup(None, "follow", self.handle_args());
    }
}

impl EditorRouter for Router {
    fn get_status(&self) -> Reply<RouteStatus> {
        let status = match self.helper.call("routerStatus", self.handle_args()) {
            Ok(status) => object_of(status),
            // A lost helper is a router that is not connected, and says why.
            Err(error) if error.message.to_string_lossy().starts_with("could not run") => {
                return Ok(RouteStatus {
                    first_warning: Some(error.message.to_string_lossy()),
                    ..RouteStatus::default()
                });
            }
            Err(error) => return Err(error),
        };
        Ok(RouteStatus {
            connected: status.get("connected").and_then(Value::as_bool) == Some(true),
            connection_state: string_of(&status, "connectionState"),
            active_port: number_of(&status, "activePort"),
            instance_id: string_of(&status, "instanceId"),
            project_name: string_of(&status, "projectName"),
            project_path: string_of(&status, "projectPath"),
            selection_source: string_of(&status, "selectionSource"),
            first_warning: string_of(&status, "warning"),
            discovered_count: number_of(&status, "discoveredCount"),
        })
    }

    fn get_bridge_client(&self) -> Option<Rc<dyn BridgeClient>> {
        let has = self.helper.call("routerClient", self.handle_args());
        if !matches!(has, Ok(Value::Bool(true))) {
            return None;
        }
        Some(Rc::new(Client {
            helper: self.helper.clone(),
            handle: self.handle,
            source: "router",
            number: 0.0,
            request: true,
        }))
    }
}

struct Imported {
    helper: Helper,
    handle: u64,
}

fn tool_of(helper: &Helper, handle: u64, index: usize, value: Value) -> Rc<dyn McpRawTool> {
    let mut tool = object_of(value);
    let metadata = object_of(tool.remove("metadata").unwrap_or(Value::Undefined));
    let flag = |key: &str| metadata.get(key).and_then(Value::as_bool);
    Rc::new(Tool {
        helper: helper.clone(),
        handle,
        index,
        name: string_of(&tool, "name").unwrap_or_default(),
        description: string_of(&tool, "description").unwrap_or_default(),
        input_schema: object_of(tool.remove("inputSchema").unwrap_or(Value::Undefined)),
        metadata: McpToolMetadata {
            category: string_of(&metadata, "category"),
            requires_bridge: flag("requiresBridge"),
            required_bridge_methods: strings_of(metadata.get("requiredBridgeMethods")),
            required_bridge_capabilities: strings_of(metadata.get("requiredBridgeCapabilities")),
            dangerous: flag("dangerous"),
            read_only: flag("readOnly"),
            timeout_ms: metadata
                .get("timeoutMs")
                .cloned()
                .unwrap_or(Value::Undefined),
            absent: string_of(&metadata, "absent"),
        },
        resolves: tool.get("resolves").and_then(Value::as_bool) == Some(true),
        brain: RefCell::default(),
    })
}

impl ImportedStradaMcp for Imported {
    fn bootstrap(&self, config: &Object) -> Reply<Bootstrapped> {
        let members = args([
            ("handle", (self.handle as f64).into()),
            ("config", config.clone().into()),
        ]);
        let mut result = object_of(self.helper.call_setup(None, "bootstrap", members)?);
        let count = |key: &str| number_of(&result, key).map_or(0, |n| n as usize);
        let (resources, prompts) = (count("resources"), count("prompts"));
        let aware = |key: &str, list: &'static str| -> Vec<Rc<dyn BridgeAware>> {
            (0..count(key))
                .map(|index| {
                    Rc::new(Aware {
                        helper: self.helper.clone(),
                        handle: self.handle,
                        list,
                        index,
                    }) as Rc<dyn BridgeAware>
                })
                .collect()
        };
        let bridge_aware_tools = aware("bridgeAwareTools", "tools");
        let bridge_aware_resources = aware("bridgeAwareResources", "resources");
        let editor_router_aware_tools = (0..count("editorRouterAwareTools"))
            .map(|index| {
                Rc::new(RouterAware {
                    helper: self.helper.clone(),
                    handle: self.handle,
                    index,
                }) as Rc<dyn EditorRouterAware>
            })
            .collect();
        let tools = match result.remove("tools") {
            Some(Value::Array(ref tools)) => tools
                .iter()
                .cloned()
                .enumerate()
                .map(|(index, tool)| tool_of(&self.helper, self.handle, index, tool))
                .collect(),
            _ => Vec::new(),
        };
        let (helper, handle) = (self.helper.clone(), self.handle);
        Ok(Bootstrapped {
            parts: BootstrapParts {
                tools,
                resource_count: resources,
                prompt_count: prompts,
                bridge_aware_tools,
                bridge_aware_resources,
                editor_router_aware_tools,
                allowed_paths: None,
                context_connected: Some(Rc::new(move |connected| {
                    let members = args([
                        ("handle", (handle as f64).into()),
                        ("connected", connected.into()),
                    ]);
                    let _ =
                        helper.call_setup(Some(&format!("context:{handle}")), "context", members);
                })),
            },
            tool_context: object_of(result.remove("toolContext").unwrap_or(Value::Undefined)),
        })
    }

    fn build(&self, router_options: &Object, manager_config: &Object) -> Reply<Built> {
        let members = args([
            ("handle", (self.handle as f64).into()),
            ("routerOptions", router_options.clone().into()),
            ("managerConfig", manager_config.clone().into()),
        ]);
        let built = object_of(self.helper.call_setup(None, "build", members)?);
        let flag = |key: &str| built.get(key).and_then(Value::as_bool) == Some(true);
        Ok(Built {
            router: flag("router").then(|| {
                Rc::new(Router {
                    helper: self.helper.clone(),
                    handle: self.handle,
                    has_retarget: flag("retarget"),
                    has_list_editors: flag("listEditors"),
                }) as Rc<dyn EditorRouter>
            }),
            bridge_manager: flag("manager").then(|| {
                Rc::new(Manager {
                    helper: self.helper.clone(),
                    handle: self.handle,
                    seen: Rc::default(),
                    destroyed: Rc::default(),
                }) as Rc<dyn BridgeManager>
            }),
        })
    }
}

/// The imports of Strada.MCP, done in the helper.
pub struct HelperStradaModules(pub Helper);

async fn import(helper: Helper, root: String) -> Reply<Rc<dyn ImportedStradaMcp>> {
    let handle = helper.next_id();
    let candidates = |relative: &str| paths_value(&module_candidates(&root, relative));
    let members = args([
        ("handle", (handle as f64).into()),
        ("bootstrap", candidates("bootstrap.ts")),
        ("registry", candidates("tools/tool-registry.ts")),
        ("bridge", candidates("bridge/bridge-manager.ts")),
        ("router", candidates("bridge/unity-editor-router.ts")),
    ]);
    helper.call_async("import", members.clone()).await?;
    helper.remember(None, "import", members);
    Ok(Rc::new(Imported { helper, handle }))
}

impl StradaModules for HelperStradaModules {
    fn import(&self, install_path: &str) -> Task<Reply<Rc<dyn ImportedStradaMcp>>> {
        start(import(self.0.clone(), install_path.to_owned()))
    }
}
