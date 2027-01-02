//! `mcp/mcp-client.ts`: connects to external MCP servers over stdio and exposes their tools as
//! ordinary tools. A server is an arbitrary executable; only its environment is constrained.

#[cfg(any(windows, test))]
mod cross_spawn;
mod names;
mod process;
mod result_schemas;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rmcp::model::{
    CallToolRequest, CallToolRequestParams, CancelledNotificationParam, ClientCapabilities,
    ClientConfig, ClientRequest, CustomRequest, Implementation, ListToolsRequest, ProtocolVersion,
};
use rmcp::service::{PeerRequestOptions, RunningService, ServiceError};
use rmcp::{ClientHandler, RoleClient, ServiceExt};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolResultMetadata,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_js::number::number_to_string;
use sb_log::{Meta, MetaValue, get_logger_safe};
use sb_proc::agents::tools::shell_env_policy::build_shell_env;
use sb_rt::{Task, TimerHandle, all, date_now, race, set_timeout, start};

pub use names::{namespaced_tool_name, namespaced_tool_names};

use process::{Server, Wire, default_environment};

const DEFAULT_STARTUP_TIMEOUT_MS: f64 = 30_000.0;
/// `DEFAULT_REQUEST_TIMEOUT_MSEC` of the SDK.
const REQUEST_TIMEOUT_MS: f64 = 60_000.0;
/// `SUPPORTED_PROTOCOL_VERSIONS` of the SDK; the first is the one asked for.
const SUPPORTED_PROTOCOL_VERSIONS: [&str; 5] = [
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
    "2024-10-07",
];

/// One configured server.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct McpServerConfig {
    /// Identifier used to namespace this server's tools.
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    /// Extra environment for the server, merged over the default-deny allowlist.
    pub env: Vec<(String, String)>,
    /// Milliseconds to wait for connect and tool discovery.
    pub startup_timeout_ms: Option<f64>,
}

/// The SDK's JSON-schema validator, for the tools that declare an `outputSchema`.
pub trait OutputSchemas {
    /// `getValidator(schema)`; the handle of the validator.
    fn compile(&self, schema: &Object) -> Result<u64, String>;
    /// `Some(errorMessage)` where the content does not match.
    fn validate(&self, validator: u64, content: &Value) -> Result<Option<String>, String>;
}

/// What a connection failed with: the message of the `Error`.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct McpClientError(pub String);

fn mcp_error(code: i64, message: &str) -> String {
    format!("MCP error {code}: {message}")
}

const CONNECTION_CLOSED: &str = "MCP error -32000: Connection closed";
const REQUEST_TIMED_OUT: &str = "MCP error -32001: Request timed out";

fn service_error(error: ServiceError) -> String {
    match error {
        ServiceError::McpError(e) => mcp_error(i64::from(e.code.0), &e.message),
        ServiceError::Timeout { .. } => REQUEST_TIMED_OUT.to_owned(),
        ServiceError::TransportClosed | ServiceError::TransportSend(_) => {
            CONNECTION_CLOSED.to_owned()
        }
        other => other.to_string(),
    }
}

struct Handler;

impl ClientHandler for Handler {
    fn get_info(&self) -> ClientConfig {
        ClientConfig::new(
            ClientCapabilities::default(),
            Implementation::new("strada-brain", "1.0.0"),
        )
        .with_protocol_version(ProtocolVersion::V_2025_11_25)
    }
}

type Running = RunningService<RoleClient, Handler>;

/// The client of one server.
struct Client {
    server: Rc<Server>,
    running: RefCell<Option<Running>>,
    closed: Cell<bool>,
}

impl Client {
    /// `request(...)`: the raw `result` of the answer.
    async fn request(self: Rc<Self>, request: ClientRequest) -> Result<serde_json::Value, String> {
        let peer = self
            .running
            .borrow()
            .as_ref()
            .filter(|_| !self.closed.get() && !self.server.output_ended())
            .map(|running| running.peer().clone());
        let Some(peer) = peer else {
            return Err("Not connected".to_owned());
        };
        let handle = peer
            .send_cancellable_request(request, PeerRequestOptions::no_options())
            .await
            .map_err(service_error)?;
        let request_id = handle.id.clone();
        let id = request_id.to_string();
        let timed: Task<Option<Result<(), String>>> = Task::pending();
        let expired = timed.clone();
        let timer = set_timeout(REQUEST_TIMEOUT_MS, move || expired.settle(None));
        let answer = start(async move {
            Some(
                handle
                    .await_response()
                    .await
                    .map(drop)
                    .map_err(service_error),
            )
        });
        let answered = race(vec![answer, timed]).await.value;
        timer.clear();
        let Some(answered) = answered else {
            let _ = peer
                .notify_cancelled(CancelledNotificationParam::new(
                    Some(request_id),
                    Some(format!("McpError: {REQUEST_TIMED_OUT}")),
                ))
                .await;
            return Err(REQUEST_TIMED_OUT.to_owned());
        };
        let raw = self.server.take_result(&id);
        answered?;
        raw.ok_or_else(|| CONNECTION_CLOSED.to_owned())
    }

    async fn close(self: Rc<Self>) {
        self.closed.set(true);
        self.server.clone().close().await;
        let running = self.running.borrow_mut().take();
        if let Some(running) = running {
            let _ = running.cancel().await;
        }
    }
}

/// What `tools/list` says about one tool.
struct Listed {
    name: String,
    description: Option<String>,
    input_schema: Object,
    validator: Option<u64>,
    output_schema: Option<Object>,
    task_required: bool,
}

fn object_of(value: &serde_json::Value) -> Object {
    let mut value = Value::from(value.clone());
    match &mut value {
        Value::Object(object) => std::mem::take(object),
        _ => Object::new(),
    }
}

/// `ListToolsResultSchema`, and `cacheToolMetadata`.
fn listed_tools(
    result: &serde_json::Value,
    schemas: Option<&Rc<dyn OutputSchemas>>,
) -> Result<Vec<Listed>, String> {
    result_schemas::check_list_result(result)?;
    let tools = result
        .get("tools")
        .and_then(serde_json::Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut out = Vec::new();
    for tool in tools {
        let member = |key: &str| tool.get(key).filter(|s| s.is_object());
        let name = tool
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let schema = member("inputSchema");
        let output = tool.get("outputSchema").filter(|s| s.is_object());
        out.push(Listed {
            name: name.to_owned(),
            description: tool
                .get("description")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            input_schema: schema.map(object_of).unwrap_or_default(),
            validator: None,
            output_schema: output.map(object_of),
            task_required: tool
                .pointer("/execution/taskSupport")
                .and_then(serde_json::Value::as_str)
                == Some("required"),
        });
    }
    // `cacheToolMetadata` runs on a result that has already been read as a whole.
    if let Some(schemas) = schemas {
        for tool in &mut out {
            if let Some(schema) = &tool.output_schema {
                tool.validator = Some(schemas.compile(schema)?);
            }
        }
    }
    Ok(out)
}

/// Flattens MCP's content blocks into one string; non-text blocks are summarised, not dropped.
fn render_content(content: &[serde_json::Value]) -> String {
    let mut parts = Vec::new();
    for block in content {
        let Some(kind) = block.get("type").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let text = block.get("text").and_then(serde_json::Value::as_str);
        if let (true, Some(text)) = (kind == "text", text) {
            parts.push(text.to_owned());
            continue;
        }
        let mime = block
            .get("mimeType")
            .and_then(serde_json::Value::as_str)
            .filter(|m| !m.is_empty())
            .map_or_else(String::new, |m| format!(" {m}"));
        parts.push(format!("[{kind}{mime}]"));
    }
    parts.join("\n")
}

/// The content and `isError` of a `CallToolResult`, as its schema reads them.
fn call_result(result: &serde_json::Value) -> Result<(Vec<serde_json::Value>, bool), String> {
    result_schemas::check_call_result(result)?;
    let content = result
        .get("content")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let is_error = result.get("isError") == Some(&serde_json::Value::Bool(true));
    Ok((content, is_error))
}

/// One tool of a server.
struct McpTool {
    name: String,
    description: String,
    listed: Listed,
    client: Rc<Client>,
    server_name: String,
    schemas: Option<Rc<dyn OutputSchemas>>,
}

impl McpTool {
    async fn call_tool(&self, input: Value) -> Result<(Vec<serde_json::Value>, bool), String> {
        let remote = &self.listed.name;
        if self.listed.task_required {
            return Err(mcp_error(
                -32600,
                &format!(
                    "Tool \"{remote}\" requires task-based execution. Use client.experimental.tasks.callToolStream() instead."
                ),
            ));
        }
        let arguments = stringify(&input)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
        let request = match arguments {
            Some(serde_json::Value::Object(arguments)) => {
                ClientRequest::CallToolRequest(CallToolRequest::new(
                    CallToolRequestParams::new(remote.clone()).with_arguments(arguments),
                ))
            }
            None if input == Value::Undefined => ClientRequest::CallToolRequest(
                CallToolRequest::new(CallToolRequestParams::new(remote.clone())),
            ),
            // The typed parameters hold an object only; the server is the one to refuse.
            arguments => ClientRequest::CustomRequest(CustomRequest::new(
                "tools/call",
                Some(serde_json::json!({ "name": remote, "arguments": arguments })),
            )),
        };
        let result = start(self.client.clone().request(request)).await?;
        let (content, is_error) = call_result(&result)?;
        if self.listed.output_schema.is_some() {
            let structured = result.get("structuredContent").filter(|s| !s.is_null());
            if structured.is_none() && !is_error {
                return Err(mcp_error(
                    -32600,
                    &format!(
                        "Tool {remote} has an output schema but did not return structured content"
                    ),
                ));
            }
            if let (Some(structured), Some(schemas), Some(validator)) =
                (structured, &self.schemas, self.listed.validator)
            {
                match schemas.validate(validator, &Value::from(structured.clone())) {
                    Ok(None) => {}
                    Ok(Some(why)) => {
                        return Err(mcp_error(
                            -32602,
                            &format!(
                                "Structured content does not match the tool's output schema: {why}"
                            ),
                        ));
                    }
                    Err(why) => {
                        return Err(mcp_error(
                            -32602,
                            &format!("Failed to validate structured content: {why}"),
                        ));
                    }
                }
            }
        }
        Ok((content, is_error))
    }
}

fn meta(members: Vec<(&str, Value)>) -> Meta {
    members
        .into_iter()
        .map(|(k, v)| (k, MetaValue::Data(v)))
        .collect()
}

#[async_trait::async_trait(?Send)]
impl IToolBase for McpTool {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        self.description.clone()
    }

    fn input_schema(&self) -> Object {
        self.listed.input_schema.clone()
    }

    async fn execute(
        &self,
        input: Object,
        _context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.run(input.into()).await
    }
}

impl McpTool {
    async fn run(&self, input: Value) -> Result<ToolExecutionResult, AppError> {
        let started_at = date_now();
        let outcome = self.call_tool(input).await;
        let metadata = Some(ToolResultMetadata {
            execution_time_ms: Some(date_now() - started_at),
            ..ToolResultMetadata::default()
        });
        Ok(match outcome {
            Ok((content, is_error)) => ToolExecutionResult {
                content: JsString::from(render_content(&content).as_str()),
                // A tool-level failure is in the payload, not a transport error.
                is_error: is_error.then_some(true),
                metadata,
            },
            Err(error) => {
                // A dead server degrades to a tool error.
                let _ = get_logger_safe().warn(
                    "[MCP] tool call failed",
                    Some(meta(vec![
                        ("server", self.server_name.as_str().into()),
                        ("tool", self.listed.name.as_str().into()),
                        ("error", error.as_str().into()),
                    ])),
                );
                ToolExecutionResult {
                    content: JsString::from(
                        format!("MCP tool {} failed: {error}", self.name).as_str(),
                    ),
                    is_error: Some(true),
                    metadata,
                }
            }
        })
    }
}

impl ITool for McpTool {
    fn is_plugin(&self) -> Option<bool> {
        Some(true)
    }

    fn execute_raw(
        &self,
        input: &Value,
        _context: &ToolContext,
    ) -> Option<LocalFuture<'_, Result<ToolExecutionResult, AppError>>> {
        Some(Box::pin(self.run(input.clone())))
    }
}

/// A connected server.
#[derive(Clone)]
pub struct McpConnection {
    pub server_name: String,
    pub tools: Vec<Rc<dyn ITool>>,
    client: Rc<Client>,
}

impl McpConnection {
    pub async fn close(&self) {
        start(self.client.clone().close()).await;
    }

    /// The server's process id.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn pid(&self) -> Option<u32> {
        self.client.server.pid()
    }
}

/// One stage of the handshake, or the deadline.
type Stage<T> = Result<T, String>;

fn deadline<T: Clone + 'static>(name: &str, timeout_ms: f64) -> (TimerHandle, Task<Stage<T>>) {
    let promise: Task<Stage<T>> = Task::pending();
    let reject = promise.clone();
    let message = format!(
        "MCP server \"{name}\" did not start within {}ms",
        number_to_string(timeout_ms)
    );
    let timer = set_timeout(timeout_ms, move || reject.settle(Err(message)));
    timer.unref();
    (timer, promise)
}

/// `client.connect(transport)`. It disconnects by itself where initialization fails, and does not
/// wait for that.
async fn connect(client: Rc<Client>, wire: Wire) -> Stage<()> {
    let outcome = handshake(client.clone(), wire).await;
    if outcome.is_err() {
        drop(start(client.close()));
    }
    outcome
}

async fn handshake(client: Rc<Client>, wire: Wire) -> Stage<()> {
    let server = client.server.clone();
    let initialize = start(async move {
        Handler
            .serve(wire)
            .await
            .map(|running| Rc::new(RefCell::new(Some(running))))
            .map_err(|e| server.initialize_error(&e))
    });
    let sdk_deadline: Task<Stage<Rc<RefCell<Option<Running>>>>> = Task::pending();
    let reject = sdk_deadline.clone();
    let timer = set_timeout(REQUEST_TIMEOUT_MS, move || {
        reject.settle(Err(REQUEST_TIMED_OUT.to_owned()));
    });
    timer.unref();
    let answered = race(vec![initialize, sdk_deadline]).await.value;
    timer.clear();
    let running = answered?;
    let running = running.borrow_mut().take();
    *client.running.borrow_mut() = running;
    client.server.refused().map_or(Ok(()), Err)
}

/// Starts one MCP server and returns its tools.
pub async fn connect_mcp_server(
    config: McpServerConfig,
    schemas: Option<Rc<dyn OutputSchemas>>,
) -> Result<McpConnection, McpClientError> {
    let source: Vec<(String, Option<String>)> = sb_log::runtime_paths::env_vars()
        .into_iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                Some(v.to_string_lossy().into_owned()),
            )
        })
        .collect();
    let built = build_shell_env(&source, &[]);
    if !built.withheld.is_empty() {
        let _ = get_logger_safe().debug(
            "[MCP] withheld parent environment from server",
            Some(meta(vec![
                ("server", config.name.as_str().into()),
                ("withheldCount", (built.withheld.len() as f64).into()),
            ])),
        );
    }

    let mut env = default_environment(&source);
    for (key, value) in built.env.iter().chain(&config.env) {
        match env.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1.clone_from(value),
            None => env.push((key.clone(), value.clone())),
        }
    }

    let timeout_ms = config
        .startup_timeout_ms
        .unwrap_or(DEFAULT_STARTUP_TIMEOUT_MS);
    let (timer, connect_deadline) = deadline::<()>(&config.name, timeout_ms);
    let list_deadline: Task<Stage<serde_json::Value>> = Task::pending();
    {
        let settle = list_deadline.clone();
        connect_deadline.react(move |result| {
            if let Err(message) = result {
                settle.settle(Err(message.clone()));
            }
        });
    }

    let spawned = Server::spawn(&config.command, &config.args, &env);
    let (server, wire) = match spawned {
        Ok(spawned) => spawned,
        Err(error) => {
            // The original's `connect` rejects, and `close` is still awaited.
            let failed: Task<Stage<()>> = start(async move { Err(error) });
            let rejected = race(vec![failed, connect_deadline]).await.value;
            timer.clear();
            start(async {}).await;
            return Err(McpClientError(rejected.err().unwrap_or_default()));
        }
    };
    let client = Rc::new(Client {
        server,
        running: RefCell::default(),
        closed: Cell::new(false),
    });

    let discovered: Result<Vec<Listed>, String> = async {
        let connecting = start(connect(client.clone(), wire));
        race(vec![connecting, connect_deadline]).await.value?;
        let request = ClientRequest::ListToolsRequest(ListToolsRequest::default());
        let listing = start(client.clone().request(request));
        let listed = race(vec![listing, list_deadline]).await.value?;
        listed_tools(&listed, schemas.as_ref())
    }
    .await;
    timer.clear();

    match discovered {
        Ok(listed) => {
            let remote: Vec<String> = listed.iter().map(|t| t.name.clone()).collect();
            let names = namespaced_tool_names(&config.name, &remote);
            let tools: Vec<Rc<dyn ITool>> = listed
                .into_iter()
                .zip(names)
                .map(|(listed, name)| {
                    Rc::new(McpTool {
                        name,
                        description: listed.description.clone().unwrap_or_else(|| {
                            format!("MCP tool {} from {}", listed.name, config.name)
                        }),
                        listed,
                        client: client.clone(),
                        server_name: config.name.clone(),
                        schemas: schemas.clone(),
                    }) as Rc<dyn ITool>
                })
                .collect();
            let _ = get_logger_safe().info(
                "[MCP] connected",
                Some(meta(vec![
                    ("server", config.name.as_str().into()),
                    ("tools", (tools.len() as f64).into()),
                ])),
            );
            Ok(McpConnection {
                server_name: config.name,
                tools,
                client,
            })
        }
        Err(error) => {
            // Never leave the child process running behind a failed connect.
            start(client.clone().close()).await;
            Err(McpClientError(error))
        }
    }
}

/// Connects every configured server, keeping the ones that work.
pub async fn connect_mcp_servers(
    configs: Vec<McpServerConfig>,
    schemas: Option<Rc<dyn OutputSchemas>>,
) -> Vec<McpConnection> {
    #[derive(Clone)]
    struct Settled(Result<McpConnection, McpClientError>);
    let tasks: Vec<Task<Settled>> = configs
        .iter()
        .map(|config| {
            let connecting = connect_mcp_server(config.clone(), schemas.clone());
            start(async move { Settled(connecting.await) })
        })
        .collect();
    let settled = if tasks.is_empty() {
        Vec::new()
    } else {
        all(tasks).await
    };

    let mut connections = Vec::new();
    for (outcome, config) in settled.into_iter().zip(&configs) {
        match outcome.0 {
            Ok(connection) => connections.push(connection),
            Err(error) => {
                let _ = get_logger_safe().warn(
                    "[MCP] server unavailable, continuing without it",
                    Some(meta(vec![
                        ("server", config.name.as_str().into()),
                        ("error", error.0.as_str().into()),
                    ])),
                );
            }
        }
    }
    connections
}
