//! Owner list W10-04: `dashboard/websocket-server.ts`, the opt-in WebSocket dashboard.

mod commands;
mod origins;
mod pushed_updates;
#[cfg(any(test, feature = "test-hooks"))]
mod test_hooks;
mod token;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_config::config::bind_host::resolve_bind_host;
use sb_config::config::config::ConfigError;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_js::trim;
use sb_log::runtime_paths::Env;
use sb_log::{Meta, get_logger_safe};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_rt::{Task, Thrown, TimerHandle, date_now, next_tick, set_interval, uncaught, yield_now};
use sb_security::security::auth_hardened::{BruteForceOptions, BruteForceProtection};
use sb_security::security::host_validation::{
    HostCheckOptions, is_allowed_host_header, resolve_allowed_hosts,
};
use sb_security::security::origin_validation::{OriginCheckOptions, is_allowed_origin};

pub use self::commands::CommandHandler;
pub use self::origins::{SplitOrigins, split_allowed_origins};
pub use self::pushed_updates::GetBudgetSnapshot;
use self::token::buffer_from;
pub(crate) use self::token::js_string_of;
use super::plugins_stats::GetPluginsStats;
use super::reply::{answer, reject_host};
use super::templates::ws_dashboard::WEBSOCKET_DASHBOARD_HTML;
use crate::channels::web::transport::http::{ConnectionGuard, Exchange, Request, Server};
use crate::channels::web::transport::sock::Sock;
use crate::channels::web::transport::ws::{WsEvents, WsSocket, handle_upgrade_at};

const METRICS_INTERVAL_MS: f64 = 1_000.0;
const HEARTBEAT_INTERVAL_MS: f64 = 30_000.0;
const HEARTBEAT_TIMEOUT_MS: f64 = 60_000.0;
const WS_RATE_LIMIT_WINDOW_MS: f64 = 60_000.0;
const WS_RATE_LIMIT_MAX_MESSAGES: usize = 120;
const DEFAULT_MAX_AUTH_ATTEMPTS: f64 = 5.0;
const DEFAULT_AUTH_LOCKOUT_MS: f64 = 5.0 * 60.0 * 1_000.0;
const MAX_PAYLOAD: u64 = 1024 * 1024;

/// `getMemoryStats`: the stats object as it goes into the frame; `None` is `undefined`.
pub type GetMemoryStats = Rc<dyn Fn() -> Option<Value>>;

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("options.port should be >= 0 and < 65536. Received type number ({}).",
        sb_js::number::number_to_string(*.0))]
    Port(f64),
}

pub struct WebSocketDashboardServerOptions {
    pub port: f64,
    /// `BIND_HOST`'s when absent.
    pub bind_host: Option<String>,
    pub auth_token: Option<String>,
    pub metrics: Rc<MetricsCollector>,
    pub get_memory_stats: GetMemoryStats,
    pub get_plugins_stats: Option<GetPluginsStats>,
    pub allowed_origins: Option<Vec<String>>,
    /// Extra Host names to serve; `HTTP_ALLOWED_HOSTS`'s when absent.
    pub allowed_hosts: Option<Vec<String>>,
    pub max_auth_attempts: Option<f64>,
    pub auth_lockout_ms: Option<f64>,
}

struct Client {
    ws: WsSocket,
    is_authenticated: Cell<bool>,
    can_execute_commands: Cell<bool>,
    client_id: String,
    last_ping: Cell<f64>,
    remote_ip: String,
    /// Sliding window of message times.
    msg_timestamps: RefCell<Vec<f64>>,
}

#[derive(Default)]
enum Listener {
    #[default]
    Closed,
    /// `listen` failed: the server objects stay, and listen to nothing.
    Stuck,
    Up(Server),
}

struct Inner {
    port: f64,
    bind_host: String,
    auth_token: String,
    command_auth_enabled: bool,
    metrics: Rc<MetricsCollector>,
    get_memory_stats: GetMemoryStats,
    get_plugins_stats: Option<GetPluginsStats>,
    allowed_origins: Vec<String>,
    origin_trust: SplitOrigins,
    allowed_hosts: Vec<String>,
    brute_force: RefCell<BruteForceProtection>,
    listener: RefCell<Listener>,
    clients: RefCell<LinkedHashMap<String, Rc<Client>>>,
    command_handlers: RefCell<LinkedHashMap<String, CommandHandler>>,
    intervals: RefCell<Vec<TimerHandle>>,
    get_budget_snapshot: RefCell<Option<GetBudgetSnapshot>>,
}

/// Clones are the same server.
#[derive(Clone)]
pub struct WebSocketDashboardServer(Rc<Inner>);

/// `Date.now()`.
fn now() -> f64 {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(now) = test_hooks::clock() {
        return now;
    }
    date_now()
}

/// `JSON.stringify({ ...message, timestamp: Date.now() })`.
fn stamped(mut message: Object) -> String {
    message.insert("timestamp", now());
    json::stringify(&Value::Object(message)).unwrap_or_default()
}

/// `randomBytes(n)`.
fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0_u8; N];
    // A system without randomness leaves zeros where Node would have thrown.
    let _ = getrandom::fill(&mut bytes);
    bytes
}

/// `timingSafeEqual`, after the lengths were compared.
fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    let differences = a.iter().zip(b).fold(0, |seen, (a, b)| seen | (a ^ b));
    a.len() == b.len() && std::hint::black_box(differences) == 0
}

/// `text.replace(placeholder, value)`, with the `$` patterns of the replacement.
fn replace_first(text: &str, placeholder: &str, value: &str) -> String {
    let Some((before, after)) = text.split_once(placeholder) else {
        return text.to_owned();
    };
    let mut out = before.to_owned();
    let mut rest = value;
    while let Some((plain, pattern)) = rest.split_once('$') {
        out.push_str(plain);
        let mut chars = pattern.chars();
        match chars.next() {
            Some('$') => out.push('$'),
            Some('&') => out.push_str(placeholder),
            Some('`') => out.push_str(before),
            Some('\'') => out.push_str(after),
            // There are no groups, so `$1` stays as it is.
            _ => {
                out.push('$');
                rest = pattern;
                continue;
            }
        }
        rest = chars.as_str();
    }
    out.push_str(rest);
    out.push_str(after);
    out
}

impl WebSocketDashboardServer {
    pub fn new(options: WebSocketDashboardServerOptions, env: &Env) -> Result<Self, ConfigError> {
        let configured = options
            .auth_token
            .as_deref()
            .map(trim)
            .filter(|token| !token.is_empty())
            .map(str::to_owned);
        let bind_host = match options.bind_host {
            Some(host) => host,
            None => resolve_bind_host(env)?,
        };
        let command_auth_enabled = configured.is_some();
        let auth_token = configured.unwrap_or_else(|| {
            let bytes: [u8; 32] = random();
            bytes.iter().map(|b| format!("{b:02x}")).collect()
        });
        let allowed_origins = options.allowed_origins.unwrap_or_default();
        let split = split_allowed_origins(&allowed_origins);
        if !split.ignored_loopback.is_empty() {
            let _ = get_logger_safe().warn(
                format!(
                    "WEBSOCKET_DASHBOARD_ALLOWED_ORIGINS: ignoring {} — a bare loopback name would trust every local port; list the full origin (e.g. http://localhost:5173)",
                    split.ignored_loopback.join(", ")
                ),
                None,
            );
        }
        if !split.allowed_hosts.is_empty() {
            let what = if split.allowed_hosts.len() == 1 {
                "is a bare host"
            } else {
                "are bare hosts"
            };
            let _ = get_logger_safe().warn(
                format!(
                    "WEBSOCKET_DASHBOARD_ALLOWED_ORIGINS: {} {what}, trusted on every scheme and port; prefer complete origins (scheme://host[:port])",
                    split.allowed_hosts.join(", ")
                ),
                None,
            );
        }
        let allowed_hosts = options
            .allowed_hosts
            .unwrap_or_else(|| resolve_allowed_hosts(|name| env.get(name).cloned()));
        let brute_force = BruteForceProtection::new(
            Some(
                options
                    .max_auth_attempts
                    .unwrap_or(DEFAULT_MAX_AUTH_ATTEMPTS),
            ),
            Some(options.auth_lockout_ms.unwrap_or(DEFAULT_AUTH_LOCKOUT_MS)),
            BruteForceOptions::default(),
        );
        Ok(Self(Rc::new(Inner {
            port: options.port,
            bind_host,
            auth_token,
            command_auth_enabled,
            metrics: options.metrics,
            get_memory_stats: options.get_memory_stats,
            get_plugins_stats: options.get_plugins_stats,
            allowed_origins,
            origin_trust: split,
            allowed_hosts,
            brute_force: RefCell::new(brute_force),
            listener: RefCell::default(),
            clients: RefCell::default(),
            command_handlers: RefCell::default(),
            intervals: RefCell::default(),
            get_budget_snapshot: RefCell::default(),
        })))
    }

    /// The bound port once listening, else the configured one.
    fn bound_port(&self) -> f64 {
        match &*self.0.listener.borrow() {
            Listener::Up(server) => f64::from(server.port()),
            _ => self.0.port,
        }
    }

    /// Whether the request's Host names this deployment.
    fn accepts_host(&self, request: &Request) -> bool {
        let mut allowed_hosts = self.0.allowed_hosts.clone();
        allowed_hosts.extend(self.0.allowed_origins.iter().cloned());
        is_allowed_host_header(
            request.header("host").as_deref(),
            &HostCheckOptions {
                allowed_hosts,
                trusted_origins: Vec::new(),
            },
        )
    }

    /// `verifyClient`.
    fn verify_client(&self, request: &Request) -> bool {
        self.accepts_host(request)
            && is_allowed_origin(
                request.header("origin").as_deref(),
                &OriginCheckOptions {
                    self_port: self.bound_port(),
                    extra_ports: Vec::new(),
                    allowed_hosts: self.0.origin_trust.allowed_hosts.clone(),
                    trusted_origins: self.0.origin_trust.trusted_origins.clone(),
                },
            )
    }

    /// A port that cannot be bound is Node's `uncaughtException`, and this never settles: the
    /// `ws` server emits the HTTP server's `error` where nobody listens, before the listener
    /// that would reject.
    pub async fn start(&self) -> Result<(), StartError> {
        if !matches!(*self.0.listener.borrow(), Listener::Closed) {
            return Ok(());
        }
        let port = self.0.port;
        if !((0.0..65_536.0).contains(&port) && port.fract() == 0.0) {
            yield_now().await;
            return Err(StartError::Port(port));
        }
        let (http, upgraded) = (self.clone(), self.clone());
        let listening = Server::listen(
            port as u16,
            &self.0.bind_host,
            Rc::new(move |exchange| http.handle_http_request(exchange)),
            Rc::new(move |request, sock, head, guard| {
                upgraded.upgrade(request, &sock, head, guard);
            }),
        );
        match listening {
            Ok(server) => *self.0.listener.borrow_mut() = Listener::Up(server),
            Err(error) => {
                *self.0.listener.borrow_mut() = Listener::Stuck;
                uncaught(Thrown(error.0));
                Task::<()>::pending().await;
            }
        }
        next_tick().await;
        if matches!(*self.0.listener.borrow(), Listener::Closed) {
            // Stopped before `listening`, which then never comes.
            Task::<()>::pending().await;
        }
        let shown = sb_js::number::number_to_string(port);
        let logger = get_logger_safe();
        let _ = logger.info(
            format!("WebSocket Dashboard running at http://localhost:{shown}"),
            None,
        );
        let _ = logger.info(
            format!("WebSocket endpoint: ws://localhost:{shown}/ws"),
            None,
        );
        if !self.0.command_auth_enabled {
            let _ = logger.info(
                "WebSocket dashboard command mode disabled because DASHBOARD_AUTH_TOKEN is not configured",
                None,
            );
        }
        self.start_intervals();
        Ok(())
    }

    pub async fn stop(&self) {
        for timer in self.0.intervals.take() {
            timer.clear();
        }
        let listener = self.0.listener.take();
        let clients = std::mem::take(&mut *self.0.clients.borrow_mut());
        for client in clients.values() {
            client.ws.terminate();
        }
        if let Listener::Up(server) = listener {
            let closed = server.close();
            server.close_all_connections();
            closed.await;
        } else {
            yield_now().await;
        }
    }

    /// `message` is `{ type, id?, payload? }`: to every open client.
    pub fn broadcast(&self, message: Object) {
        let data = stamped(message);
        for client in self.clients() {
            client.ws.send(&data);
        }
    }

    fn send_to_authenticated(&self, data: &str) {
        for client in self.clients() {
            if client.is_authenticated.get() {
                client.ws.send(data);
            }
        }
    }

    fn clients(&self) -> Vec<Rc<Client>> {
        self.0.clients.borrow().values().cloned().collect()
    }

    pub fn get_client_count(&self) -> usize {
        self.0.clients.borrow().len()
    }

    pub fn get_authenticated_client_count(&self) -> usize {
        let clients = self.0.clients.borrow();
        clients
            .values()
            .filter(|c| c.is_authenticated.get())
            .count()
    }

    fn handle_http_request(&self, exchange: Exchange) {
        let Exchange { req, res, .. } = exchange;
        if !self.accepts_host(&req) {
            reject_host(&res);
            return;
        }
        match req.url.as_str() {
            "/health" => {
                let mut body = Object::new();
                body.insert("status", "ok");
                body.insert("websocket", true);
                body.insert("clients", self.get_client_count() as f64);
                let body = json::stringify(&Value::Object(body)).unwrap_or_default();
                answer(&res, 200, "application/json", &body);
            }
            "/" => {
                let page = self.render_dashboard_html();
                answer(&res, 200, "text/html; charset=utf-8", &page);
            }
            _ => answer(&res, 404, "text/plain", "Not Found"),
        }
    }

    fn render_dashboard_html(&self) -> String {
        // The token is never handed to the page: `BOOTSTRAP_AUTH_TOKEN` is always `null`.
        let page = replace_first(WEBSOCKET_DASHBOARD_HTML, "__BOOTSTRAP_AUTH_TOKEN__", "null");
        replace_first(&page, "__BOOTSTRAP_COMMANDS__", &self.bootstrap_commands())
    }

    /// The `upgrade` of the `ws` server: the handshake, then the connection.
    fn upgrade(&self, request: Request, sock: &Sock, head: Vec<u8>, guard: ConnectionGuard) {
        let socket = handle_upgrade_at(&request, sock, MAX_PAYLOAD, Some("/ws"), |request| {
            self.verify_client(request)
        });
        let Some(socket) = socket else { return };
        let events = self.handle_ws_connection(&socket, request.remote_address);
        socket.run(events, head, guard);
    }

    fn handle_ws_connection(&self, ws: &WsSocket, remote: Option<String>) -> Rc<Connection> {
        let client_id = format!("client_{}", sb_js::uuid_v4(random()));
        let command_auth = self.0.command_auth_enabled;
        let client = Rc::new(Client {
            ws: ws.clone(),
            is_authenticated: Cell::new(!command_auth),
            can_execute_commands: Cell::new(false),
            client_id: client_id.clone(),
            last_ping: Cell::new(now()),
            remote_ip: remote.unwrap_or_else(|| "unknown".to_owned()),
            msg_timestamps: RefCell::default(),
        });
        self.0
            .clients
            .borrow_mut()
            .insert(client_id.clone(), client.clone());
        let mut meta = Meta::new();
        meta.insert("clientId", client_id.as_str());
        meta.insert("ip", client.remote_ip.as_str());
        let _ = get_logger_safe().info("WebSocket client connected", Some(meta));

        let message = match (command_auth, "Please authenticate", "Read-only dashboard") {
            (true, ask, _) => ask,
            (false, _, read_only) => read_only,
        };
        let mut payload = Object::new();
        payload.insert("requiresAuth", command_auth);
        payload.insert("commandMode", command_auth);
        payload.insert("readOnly", !command_auth);
        payload.insert("message", message);
        self.send(&client, "auth", None, Some(Value::Object(payload)));
        Rc::new(Connection {
            server: self.clone(),
            client,
        })
    }

    fn on_message(&self, client: &Rc<Client>, data: &[u8]) {
        let now = now();
        {
            let mut times = client.msg_timestamps.borrow_mut();
            times.retain(|t| now - t < WS_RATE_LIMIT_WINDOW_MS);
            if times.len() >= WS_RATE_LIMIT_MAX_MESSAGES {
                drop(times);
                let error = "Rate limit exceeded. Try again later.";
                self.send_error(client, error.into(), None);
                return;
            }
            times.push(now);
        }
        let text = String::from_utf8_lossy(data);
        let handled = json::parse(&text)
            .ok()
            .and_then(|message| self.handle_message(client, &message));
        if handled.is_none() {
            self.send_error(client, "Invalid JSON message".into(), None);
        }
    }

    /// `None` where the original throws.
    fn handle_message(&self, client: &Rc<Client>, message: &Value) -> Option<()> {
        let empty = Object::new();
        let fields = match message {
            // `null.type`.
            Value::Null => return None,
            Value::Object(fields) => fields,
            _ => &empty,
        };
        let kind = fields.get("type");
        match kind
            .and_then(Value::as_str)
            .and_then(JsString::to_utf8)
            .as_deref()
        {
            Some("auth") => self.handle_auth(client, fields.get("payload"))?,
            Some("ping") => {
                let payload = Value::Object(Object::new());
                self.send(client, "pong", None, Some(payload));
            }
            Some("pong") => client.last_ping.set(now()),
            Some("command") => {
                if client.is_authenticated.get() && client.can_execute_commands.get() {
                    self.handle_command(client, fields);
                } else {
                    let error = commands::refusal(self.0.command_auth_enabled);
                    self.send_error(client, error.into(), None);
                }
            }
            _ => {
                let mut error = JsString::from("Unknown message type: ");
                error.push(&js_string_of(kind.unwrap_or(&Value::Undefined)).ok()?);
                self.send_error(client, error, None);
            }
        }
        Some(())
    }

    fn handle_auth(&self, client: &Client, payload: Option<&Value>) -> Option<()> {
        if !self.0.command_auth_enabled {
            client.is_authenticated.set(true);
            client.can_execute_commands.set(false);
            let mut answer = Object::new();
            answer.insert("message", "Read-only dashboard");
            answer.insert("readOnly", true);
            self.send(client, "auth_success", None, Some(Value::Object(answer)));
            return Some(());
        }

        let check = self
            .0
            .brute_force
            .borrow_mut()
            .can_attempt(&client.remote_ip);
        if !check.allowed {
            let mut answer = Object::new();
            answer.insert("message", "Too many failed attempts. Try again later.");
            if let Some(retry_after) = check.retry_after {
                answer.insert("retryAfter", retry_after);
            }
            self.send(client, "auth_error", None, Some(Value::Object(answer)));
            return Some(());
        }

        let token = match payload {
            Some(Value::Object(payload)) => payload.get("token"),
            _ => None,
        };
        let empty = Value::String(JsString::new());
        let token = match token {
            None | Some(Value::Null) => &empty,
            Some(token) => token,
        };
        let expected = self.0.auth_token.as_bytes();
        let given = buffer_from(token, expected.len()).ok()?;
        let matches = given.is_some_and(|given| same_bytes(&given, expected));
        let mut meta = Meta::new();
        meta.insert("clientId", client.client_id.as_str());
        let mut answer = Object::new();
        if matches {
            client.is_authenticated.set(true);
            client.can_execute_commands.set(true);
            self.0
                .brute_force
                .borrow_mut()
                .record_success(&client.remote_ip);
            answer.insert("message", "Authenticated successfully");
            self.send(client, "auth_success", None, Some(Value::Object(answer)));
            let _ = get_logger_safe().info("Client authenticated", Some(meta));
        } else {
            self.0
                .brute_force
                .borrow_mut()
                .record_failure(&client.remote_ip);
            let attempts = self
                .0
                .brute_force
                .borrow()
                .get_attempt_count(&client.remote_ip);
            answer.insert("message", "Invalid token");
            self.send(client, "auth_error", None, Some(Value::Object(answer)));
            meta.insert("attempts", attempts);
            let _ = get_logger_safe().warn("Authentication failed", Some(meta));
        }
        Some(())
    }

    fn send(&self, client: &Client, kind: &str, id: Option<Value>, payload: Option<Value>) {
        if !client.ws.is_open() {
            return;
        }
        let mut message = Object::new();
        message.insert("type", kind);
        if let Some(id) = id {
            message.insert("id", id);
        }
        if let Some(payload) = payload {
            message.insert("payload", payload);
        }
        client.ws.send(&stamped(message));
    }

    fn send_error(&self, client: &Client, error: JsString, id: Option<Value>) {
        let mut payload = Object::new();
        payload.insert("error", Value::String(error));
        self.send(client, "error", id, Some(Value::Object(payload)));
    }

    fn start_intervals(&self) {
        #[cfg(any(test, feature = "test-hooks"))]
        if test_hooks::manual() {
            return;
        }
        let server = self.clone();
        let push = set_interval(METRICS_INTERVAL_MS, move || server.push_metrics());
        let server = self.clone();
        let beat = set_interval(HEARTBEAT_INTERVAL_MS, move || server.heartbeat());
        *self.0.intervals.borrow_mut() = vec![push, beat];
    }

    /// The metrics interval.
    fn push_metrics(&self) {
        if self.get_authenticated_client_count() == 0 {
            return;
        }
        let memory = (self.0.get_memory_stats)();
        let mut snapshot = self.0.metrics.get_snapshot(None).to_value();
        let Value::Object(payload) = &mut snapshot else {
            return;
        };
        if let Some(memory) = memory.filter(|m| !matches!(m, Value::Undefined)) {
            payload.insert("memoryStats", memory);
        }
        // Owner list W10-31: nothing supplies the plugin count.
        if let Some(plugins) = self.0.get_plugins_stats.as_ref().and_then(|get| get()) {
            payload.insert("plugins", plugins.to_value());
        }
        payload.insert("connectedClients", self.get_client_count() as f64);
        let authenticated = self.get_authenticated_client_count() as f64;
        payload.insert("authenticatedClients", authenticated);
        // Owner list W10-12.
        payload.insert("budget", self.budget());
        let mut message = Object::new();
        message.insert("type", "metrics");
        message.insert("payload", snapshot);
        self.send_to_authenticated(&stamped(message));
    }

    /// The heartbeat interval.
    fn heartbeat(&self) {
        let now = now();
        for client in self.clients() {
            if now - client.last_ping.get() > HEARTBEAT_TIMEOUT_MS {
                let mut meta = Meta::new();
                meta.insert("clientId", client.client_id.as_str());
                let _ = get_logger_safe().warn("Client heartbeat timeout", Some(meta));
                client.ws.close(None, b"");
                self.0.clients.borrow_mut().remove(&client.client_id);
            } else {
                self.send(&client, "ping", None, None);
            }
        }
    }
}

/// The listeners of one client's socket.
struct Connection {
    server: WebSocketDashboardServer,
    client: Rc<Client>,
}

impl WsEvents for Connection {
    fn message(&self, data: Vec<u8>) {
        self.server.on_message(&self.client, &data);
    }

    /// Nobody listens: only a `pong` message of the dashboard's counts.
    fn pong(&self) {}

    fn gone(&self) {
        let id = &self.client.client_id;
        self.server.0.clients.borrow_mut().remove(id);
        let mut meta = Meta::new();
        meta.insert("clientId", id.as_str());
        let _ = get_logger_safe().info("WebSocket client disconnected", Some(meta));
    }

    fn error(&self, message: &str) {
        let id = &self.client.client_id;
        let mut meta = Meta::new();
        meta.insert("clientId", id.as_str());
        meta.insert("error", message);
        let _ = get_logger_safe().error("WebSocket client error", Some(meta));
        self.server.0.clients.borrow_mut().remove(id);
    }
}
