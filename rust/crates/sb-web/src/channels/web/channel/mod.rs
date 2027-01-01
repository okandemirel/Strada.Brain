//! `channels/web/channel.ts`: the browser chat channel. An HTTP server for the portal's files,
//! attachments and the dashboard proxy, and a WebSocket server for the chat.

mod confirmations;
mod delivery;
mod http;
mod hub_member;
mod inbound;
mod monitor_cache;
mod protocol;
mod session;
#[cfg(any(test, feature = "test-hooks"))]
mod test_hooks;
mod verify_runner;

#[cfg(any(test, feature = "test-hooks"))]
pub use test_hooks::TestListener;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelInteractive, IChannelReceiver, IChannelRichMessaging, IChannelStreaming,
    MessageHandler,
};
use sb_contracts::channels::channel_interface::{
    Channel, IChannelAdapter, InstanceStanding, PostSetupBootstrapHandler, TaskOwnerResolver,
    WorkspaceBusEmitter,
};
use sb_contracts::learning::feedback::response_attribution::ResponseFeedbackPort;
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_log::runtime_paths::Env;
use sb_log::{Meta, MetaValue, get_logger_safe};
use sb_proc::host::{Host, SystemHost};
use sb_rt::channels::single_flight_cache::SingleFlightCache;
use sb_rt::common::lru_cache::LruCache;
use sb_rt::{Task, TimerHandle, date_now, next_tick, set_interval, start};
use sb_security::channels::web::web_identity_store::WebIdentityStore;
use sb_security::security::host_validation::resolve_allowed_hosts;
use sb_sqlite::{Db, DbError};

use super::identity_issue_limiter::IdentityIssueLimiter;
use super::node_bytes::random_uuid;
use super::transport::http::{ConnectionGuard, Exchange, Request, Server};
use super::transport::sock::Sock;
use super::transport::ws::{self, WsEvents, WsSocket};
use super::web_attachment_store::{AttachmentStoreOptions, WebAttachmentStore};
use super::ws_protocol::WS_MAX_PAYLOAD_BYTES;

pub use http::static_files::get_canonical_web_redirect_target;

/// Measured build status for the portal. The argument is `measure`.
pub type BuildStatusProvider = Rc<dyn Fn(bool) -> LocalFuture<'static, Result<Value, AppError>>>;

/// How long a `disconnect` or a reconnect leaves a chat reclaimable.
const RECONNECT_TTL_MS: f64 = 5.0 * 60.0 * 1000.0;
/// How long a confirmation prompt waits for an answer.
const CONFIRMATION_TTL_MS: f64 = 5.0 * 60.0 * 1000.0;
const WS_HEARTBEAT_MS: f64 = 30.0 * 1000.0;
const MAX_MONITOR_ROOTS: f64 = 20.0;
const ATTACHMENT_TTL_MS: f64 = 24.0 * 60.0 * 60_000.0;
const MAX_SERVED_ATTACHMENTS: f64 = 200.0;

/// Every failure of the channel, with the original's message.
#[derive(Clone, Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Db(#[from] DbError),
    #[error("{0}")]
    Config(String),
    #[error("{0}")]
    Listen(String),
}

impl From<Error> for AppError {
    fn from(error: Error) -> Self {
        AppError::new(error.to_string())
    }
}

#[derive(Clone, Debug, Default)]
pub struct WebChannelOptions {
    pub dashboard_auth_token: Option<String>,
    /// Address to bind; loopback unless `BIND_HOST` says otherwise.
    pub bind_host: Option<String>,
    pub identity_db_path: Option<String>,
    /// Where attachment records live; in memory by default.
    pub attachment_db_path: Option<String>,
    /// Complete origins the portal is reached through besides its own bound port.
    pub trusted_origins: Option<Vec<String>>,
    /// Hostnames besides loopback and IP literals whose `Host` the portal answers.
    pub allowed_hosts: Option<Vec<String>>,
}

/// What the original takes from the process.
#[derive(Clone)]
pub struct WebChannelDeps {
    pub db: Db,
    /// `process.env`.
    pub env: Env,
    /// The directories that may hold the portal: the packaged `static/` first, then the build
    /// outputs.
    pub static_candidates: Vec<String>,
    /// Where the SQLite maintenance lock is looked for.
    pub strada_home: String,
    /// What runs the verify checks.
    pub host: Rc<dyn Host>,
}

impl WebChannelDeps {
    pub fn new(db: Db, env: Env, static_candidates: Vec<String>, strada_home: String) -> Self {
        Self {
            db,
            env,
            static_candidates,
            strada_home,
            host: Rc::new(SystemHost::default()),
        }
    }
}

/// One socket's session.
struct Client {
    ws: WsSocket,
    chat_id: RefCell<String>,
    reconnect_token: RefCell<String>,
    profile_id: RefCell<String>,
    /// Message count in the current rate-limit window.
    msg_count: Cell<f64>,
    window_start: Cell<f64>,
    is_alive: Cell<bool>,
    /// The socket completed `session_init` / `reconnect`.
    session_initialized: Cell<bool>,
    remote_address: Option<String>,
}

/// `RecentlyDisconnectedSession`.
struct RecentlyDisconnected {
    disconnected_at: f64,
    reconnect_token: String,
    /// The identity that owned the chat.
    profile_id: String,
    msg_count: f64,
    window_start: f64,
}

/// `PendingConfirmation`.
struct PendingConfirmation {
    resolve: Task<JsString>,
    timer: TimerHandle,
    chat_id: String,
}

/// An answered confirmation.
struct SettledConfirmation {
    chat_id: String,
    option: JsString,
    expires_at: f64,
}

/// `os.tmpdir()`.
fn tmpdir(env: &Env) -> String {
    if cfg!(windows) {
        return sb_log::node_process::windows_tmpdir(|name| {
            env.iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone())
        });
    }
    let dir = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .find_map(|name| env.get(*name).filter(|dir| !dir.is_empty()))
        .map_or("/tmp", String::as_str);
    match dir.strip_suffix('/') {
        Some(cut) if !cut.is_empty() => cut.to_owned(),
        _ => dir.to_owned(),
    }
}

/// `map.set(key, value)`: an existing key keeps its place.
fn map_set<V>(map: &mut LinkedHashMap<String, V>, key: &str, value: V) {
    match map.get_mut(key) {
        Some(slot) => *slot = value,
        None => {
            map.insert(key.to_owned(), value);
        }
    }
}

struct Inner {
    port: f64,
    dashboard_port: f64,
    options: WebChannelOptions,
    env: Env,
    host: Rc<dyn Host>,
    server: RefCell<Option<Server>>,
    handler: RefCell<Option<MessageHandler>>,
    healthy: Cell<bool>,
    /// Set at the start of `disconnect` so that late socket events leave the maps empty.
    shutting_down: Cell<bool>,
    clients: RefCell<LinkedHashMap<String, Rc<Client>>>,
    pending_confirmations: RefCell<LinkedHashMap<String, PendingConfirmation>>,
    /// Confirmations already answered, so that a re-sent reply is acked again.
    settled_confirmations: RefCell<LinkedHashMap<String, SettledConfirmation>>,
    recently_disconnected: RefCell<LinkedHashMap<String, RecentlyDisconnected>>,
    post_setup_handler: RefCell<Option<PostSetupBootstrapHandler>>,
    post_setup_consumed: Cell<bool>,
    feedback_port: RefCell<Option<Rc<dyn ResponseFeedbackPort>>>,
    /// The text the client already has for each active stream.
    stream_sent_texts: RefCell<LinkedHashMap<String, JsString>>,
    /// streamId → chatId.
    stream_chat_ids: RefCell<LinkedHashMap<String, String>>,
    static_dir: RefCell<String>,
    packaged_static_dir: Option<String>,
    identity_store: WebIdentityStore,
    identity_issue_limiter: RefCell<IdentityIssueLimiter>,
    attachment_store: WebAttachmentStore,
    workspace_bus_emitter: RefCell<Option<WorkspaceBusEmitter>>,
    build_status_provider: RefCell<Option<BuildStatusProvider>>,
    /// One delivery measurement at a time, reused for 10 s.
    measured_build_status: SingleFlightCache<Value, AppError>,
    /// The cached monitor frames of each DAG root; index 0 is the dag frame.
    monitor_snapshots: RefCell<LruCache<JsString, monitor_cache::Frames>>,
    last_monitor_root: RefCell<Option<JsString>>,
    /// Answer frames that found no live socket, per chat.
    pending_delivery: RefCell<LinkedHashMap<String, Vec<Value>>>,
    /// chatId → the identity that owns it, kept past disconnect.
    profile_by_chat: RefCell<LruCache<String, String>>,
    link_scope_key: RefCell<Option<Vec<u8>>>,
    bind_host: String,
    allowed_hosts: Vec<String>,
    trusted_origins: RefCell<Option<Rc<Vec<String>>>>,
    /// chatId → the check type of its running verification.
    inflight_verify: RefCell<LinkedHashMap<String, &'static str>>,
    task_owner_resolver: RefCell<Option<TaskOwnerResolver>>,
    reconnect_cleanup: RefCell<Option<TimerHandle>>,
    heartbeat: RefCell<Option<TimerHandle>>,
}

/// `WebChannel`. Clones are the same channel.
#[derive(Clone)]
pub struct WebChannel(Rc<Inner>);

fn meta(entries: &[(&str, MetaValue)]) -> Option<Meta> {
    Some(entries.iter().cloned().collect())
}

/// A log call never fails its caller.
fn log_warn(message: &str, entries: &[(&str, MetaValue)]) {
    let _ = get_logger_safe().warn(message, meta(entries));
}

fn log_debug(message: &str, entries: &[(&str, MetaValue)]) {
    let _ = get_logger_safe().debug(message, meta(entries));
}

/// An object of a frame or a body, members in the order given.
fn object<const N: usize>(members: [(&str, Value); N]) -> Value {
    let mut out = json::Object::new();
    for (key, value) in members {
        out.insert(key, value);
    }
    Value::Object(out)
}

fn stringify(value: &Value) -> String {
    // Frames are made of parsed or plain values; only unbounded nesting could fail.
    json::stringify(value).unwrap_or_default()
}

fn is_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

struct ConnectionEvents {
    channel: WebChannel,
    client: Rc<Client>,
    /// The `chatId` of the connection, which only the first frame may move.
    chat_id: RefCell<String>,
    assigned_id: Cell<bool>,
}

impl WsEvents for ConnectionEvents {
    fn message(&self, data: Vec<u8>) {
        self.channel.clone().on_ws_message(self, &data);
    }

    fn pong(&self) {
        self.client.is_alive.set(true);
    }

    fn gone(&self) {
        let chat_id = self.chat_id.borrow().clone();
        self.channel.handle_disconnect(&chat_id, &self.client.ws);
    }
}

impl WebChannel {
    pub fn new(
        port: f64,
        dashboard_port: f64,
        options: WebChannelOptions,
        deps: WebChannelDeps,
    ) -> Result<Self, Error> {
        let WebChannelDeps {
            db,
            env,
            static_candidates,
            strada_home,
            host,
        } = deps;
        let static_dir = http::static_files::resolve_static_dir(&static_candidates);
        let allowed_hosts = options
            .allowed_hosts
            .clone()
            .unwrap_or_else(|| resolve_allowed_hosts(|name| env.get(name).cloned()));
        let identity_store =
            WebIdentityStore::new(db.clone(), options.identity_db_path.as_deref(), None)?;
        let tmp_dir = tmpdir(&env);
        let attachment_store = WebAttachmentStore::new(
            db,
            AttachmentStoreOptions {
                db_path: options
                    .attachment_db_path
                    .clone()
                    .unwrap_or_else(|| ":memory:".to_owned()),
                ttl_ms: ATTACHMENT_TTL_MS,
                max_entries: MAX_SERVED_ATTACHMENTS,
                strada_home,
                tmp_dir,
                ..AttachmentStoreOptions::default()
            },
        )?;
        let bind_host = match options.bind_host.clone() {
            Some(host) => host,
            None => sb_config::config::bind_host::resolve_bind_host(&env)
                .map_err(|e| Error::Config(e.to_string()))?,
        };
        Ok(Self(Rc::new(Inner {
            port,
            dashboard_port,
            options,
            env,
            host,
            server: RefCell::default(),
            handler: RefCell::default(),
            healthy: Cell::new(false),
            shutting_down: Cell::new(false),
            clients: RefCell::default(),
            pending_confirmations: RefCell::default(),
            settled_confirmations: RefCell::default(),
            recently_disconnected: RefCell::default(),
            post_setup_handler: RefCell::default(),
            post_setup_consumed: Cell::new(false),
            feedback_port: RefCell::default(),
            stream_sent_texts: RefCell::default(),
            stream_chat_ids: RefCell::default(),
            static_dir: RefCell::new(static_dir),
            packaged_static_dir: static_candidates.first().cloned(),
            identity_store,
            identity_issue_limiter: RefCell::default(),
            attachment_store,
            workspace_bus_emitter: RefCell::default(),
            build_status_provider: RefCell::default(),
            measured_build_status: SingleFlightCache::new(10_000.0),
            monitor_snapshots: RefCell::new(LruCache::new(MAX_MONITOR_ROOTS)),
            last_monitor_root: RefCell::default(),
            pending_delivery: RefCell::default(),
            profile_by_chat: RefCell::new(LruCache::new(500.0)),
            link_scope_key: RefCell::default(),
            bind_host,
            allowed_hosts,
            trusted_origins: RefCell::default(),
            inflight_verify: RefCell::default(),
            task_owner_resolver: RefCell::default(),
            reconnect_cleanup: RefCell::default(),
            heartbeat: RefCell::default(),
        })))
    }

    /// The original's tests assign the private `staticDir`.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn set_static_dir(&self, dir: String) {
        *self.0.static_dir.borrow_mut() = dir;
    }

    /// Push the current build status to every connected client.
    pub async fn broadcast_build_status(self) {
        let provider = self.0.build_status_provider.borrow().clone();
        let Some(provider) = provider else { return };
        if self.0.clients.borrow().is_empty() {
            return;
        }
        match start(provider(false)).await {
            Ok(status) => self.broadcast_raw(&stringify(&object([
                ("type", "campaign:status".into()),
                ("payload", status),
                ("timestamp", date_now().into()),
            ]))),
            Err(error) => log_warn(
                "[WebChannel] build status broadcast failed",
                &[("error", error.message.into())],
            ),
        }
    }

    pub fn set_build_status_provider(&self, provider: Option<BuildStatusProvider>) {
        *self.0.build_status_provider.borrow_mut() = provider;
        self.0.measured_build_status.clear();
    }

    /// The port this server is reachable on: the bound one once listening.
    pub fn bound_port(&self) -> u16 {
        self.0
            .server
            .borrow()
            .as_ref()
            .map_or(self.0.port as u16, Server::port)
    }

    async fn listen(self) -> Result<(), Error> {
        let channel = self.clone();
        let upgraded = self.clone();
        // `listen` throws for a port that is none.
        let port = self.0.port;
        if !(0.0..65_536.0).contains(&port) || port.fract() != 0.0 {
            return Err(Error::Listen(format!(
                "options.port should be >= 0 and < 65536. Received type number ({}).",
                sb_js::number::number_to_string(port)
            )));
        }
        let server = Server::listen(
            port as u16,
            &self.0.bind_host,
            Rc::new(move |exchange: Exchange| channel.clone().serve(exchange)),
            Rc::new(move |request, sock, head, guard| {
                upgraded.upgrade(request, &sock, head, guard);
            }),
        )
        .map_err(|e| Error::Listen(e.0))?;
        *self.0.server.borrow_mut() = Some(server);
        // The `listening` event.
        next_tick().await;

        self.0.healthy.set(true);
        let weak = Rc::downgrade(&self.0);
        let cleanup = set_interval(RECONNECT_TTL_MS, move || {
            if let Some(inner) = weak.upgrade() {
                WebChannel(inner).prune_reconnect_map();
            }
        });
        *self.0.reconnect_cleanup.borrow_mut() = Some(cleanup);
        let weak = Rc::downgrade(&self.0);
        let heartbeat = set_interval(WS_HEARTBEAT_MS, move || {
            if let Some(inner) = weak.upgrade() {
                WebChannel(inner).ws_heartbeat_tick();
            }
        });
        *self.0.heartbeat.borrow_mut() = Some(heartbeat);

        sb_log::patient::console_log(&format!(
            "Web channel running at http://{}:{}",
            self.0.bind_host,
            sb_js::number::number_to_string(self.0.port)
        ));
        Ok(())
    }

    fn prune_reconnect_map(&self) {
        let now = date_now();
        self.0
            .recently_disconnected
            .borrow_mut()
            .retain(|_, session| now - session.disconnected_at <= RECONNECT_TTL_MS);
        let clients = self.0.clients.borrow();
        let recent = self.0.recently_disconnected.borrow();
        self.0
            .pending_delivery
            .borrow_mut()
            .retain(|id, _| clients.contains_key(id) || recent.contains_key(id));
    }

    /// Terminates clients that did not answer the last ping, then pings the rest.
    fn ws_heartbeat_tick(&self) {
        let clients: Vec<Rc<Client>> = self.0.clients.borrow().values().cloned().collect();
        for client in clients {
            if !client.is_alive.get() {
                client.ws.terminate();
                continue;
            }
            client.is_alive.set(false);
            client.ws.ping();
        }
    }

    async fn close(self) -> Result<(), Error> {
        self.0.healthy.set(false);
        self.0.shutting_down.set(true);
        if let Some(timer) = self.0.reconnect_cleanup.borrow().as_ref() {
            timer.clear();
        }
        if let Some(timer) = self.0.heartbeat.borrow().as_ref() {
            timer.clear();
        }
        self.0.recently_disconnected.borrow_mut().clear();
        // The verify slots stay: each spawn releases its own.
        self.0.monitor_snapshots.borrow_mut().clear();
        *self.0.last_monitor_root.borrow_mut() = None;
        self.0.pending_delivery.borrow_mut().clear();

        let pending = std::mem::take(&mut *self.0.pending_confirmations.borrow_mut());
        for (_, confirmation) in pending {
            confirmation.timer.clear();
            confirmation.resolve.settle("timeout".into());
        }
        self.0.settled_confirmations.borrow_mut().clear();
        self.0.stream_sent_texts.borrow_mut().clear();
        self.0.stream_chat_ids.borrow_mut().clear();

        let clients: Vec<Rc<Client>> = self.0.clients.borrow().values().cloned().collect();
        for client in clients {
            client.ws.close(Some(1000), b"Server shutting down");
        }
        self.0.clients.borrow_mut().clear();
        self.0.identity_store.close()?;
        self.0.attachment_store.close()?;

        let server = self.0.server.borrow().clone();
        let closed = match server {
            Some(server) => server.close(),
            None => {
                let done = Task::pending();
                done.settle(());
                done
            }
        };
        closed.await;
        Ok(())
    }

    /// Sends a message text to every connected client, and keeps the monitor frames for replay.
    pub fn broadcast_raw(&self, message: &str) {
        let origin = self.cache_monitor_frame(message);
        // One instance snapshot for the whole fan-out.
        let facts = origin.as_ref().map(|_| self.instance_facts());
        let clients: Vec<Rc<Client>> = self.0.clients.borrow().values().cloned().collect();
        for client in clients {
            if !client.ws.is_open() {
                continue;
            }
            let profile_id = client.profile_id.borrow().clone();
            if !self.monitor_frame_visible_to(origin.as_ref(), &profile_id, facts.as_ref()) {
                continue;
            }
            client.ws.send(message);
        }
    }

    /// The upgrade of a request: `verifyClient`, the 101 and the connection.
    fn upgrade(&self, request: Request, sock: &Sock, head: Vec<u8>, guard: ConnectionGuard) {
        let socket = ws::handle_upgrade(&request, sock, WS_MAX_PAYLOAD_BYTES, |request| {
            self.accepts_host(request) && self.accepts_ws_origin(request)
        });
        let Some(socket) = socket else { return };
        let events = self.handle_ws_connection(&socket, request.remote_address);
        socket.run(events, head, guard);
    }

    fn handle_ws_connection(
        &self,
        ws: &WsSocket,
        remote_address: Option<String>,
    ) -> Rc<ConnectionEvents> {
        let chat_id = random_uuid();
        let client = Rc::new(Client {
            ws: ws.clone(),
            chat_id: RefCell::new(chat_id.clone()),
            reconnect_token: RefCell::new(session::generate_reconnect_token()),
            profile_id: RefCell::new(chat_id.clone()),
            msg_count: Cell::new(0.0),
            window_start: Cell::new(date_now()),
            is_alive: Cell::new(true),
            session_initialized: Cell::new(false),
            remote_address: remote_address.filter(|a| !a.is_empty()),
        });
        map_set(&mut self.0.clients.borrow_mut(), &chat_id, client.clone());
        // A temporary `connected` frame, replaced after `session_init`.
        self.send_json(
            ws,
            &object([
                ("type", "connected".into()),
                ("chatId", chat_id.as_str().into()),
                (
                    "reconnectToken",
                    client.reconnect_token.borrow().as_str().into(),
                ),
            ]),
        );
        Rc::new(ConnectionEvents {
            channel: self.clone(),
            client,
            chat_id: RefCell::new(chat_id),
            assigned_id: Cell::new(false),
        })
    }

    /// The `'close'` and `'error'` listener of a socket.
    fn handle_disconnect(&self, chat_id: &str, ws: &WsSocket) {
        if self.0.shutting_down.get() {
            return;
        }
        let current = self.0.clients.borrow().get(chat_id).cloned();
        let Some(current) = current.filter(|current| current.ws.same(ws)) else {
            return;
        };
        self.0.clients.borrow_mut().remove(chat_id);
        map_set(
            &mut self.0.recently_disconnected.borrow_mut(),
            chat_id,
            RecentlyDisconnected {
                disconnected_at: date_now(),
                reconnect_token: current.reconnect_token.borrow().clone(),
                msg_count: current.msg_count.get(),
                window_start: current.window_start.get(),
                profile_id: current.profile_id.borrow().clone(),
            },
        );
        let streams: Vec<String> = self
            .0
            .stream_chat_ids
            .borrow()
            .iter()
            .filter(|(_, chat)| *chat == chat_id)
            .map(|(stream, _)| stream.clone())
            .collect();
        for stream in streams {
            self.0.stream_sent_texts.borrow_mut().remove(&stream);
            self.0.stream_chat_ids.borrow_mut().remove(&stream);
        }
        // Pending confirmations stay: the chat can be reclaimed.
    }

    fn consume_post_setup_bootstrap(
        &self,
        context: sb_values::common::setup_contract::PostSetupBootstrapContext,
    ) {
        let handler = self.0.post_setup_handler.borrow().clone();
        let Some(handler) = handler else { return };
        if self.0.post_setup_consumed.replace(true) {
            return;
        }
        // Best-effort: a failure is not retried.
        drop(start(handler(context)));
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for WebChannel {
    fn name(&self) -> String {
        "web".to_owned()
    }

    async fn connect(&self) -> Result<(), AppError> {
        Ok(start(self.clone().listen()).await?)
    }

    async fn disconnect(&self) -> Result<(), AppError> {
        Ok(start(self.clone().close()).await?)
    }

    fn is_healthy(&self) -> bool {
        self.0.healthy.get()
    }
}

impl IChannelReceiver for WebChannel {
    fn on_message(&self, handler: MessageHandler) {
        *self.0.handler.borrow_mut() = Some(handler);
    }
}

impl Channel for WebChannel {
    fn streaming(&self) -> Option<&dyn IChannelStreaming> {
        Some(self)
    }

    fn rich_messaging(&self) -> Option<&dyn IChannelRichMessaging> {
        Some(self)
    }

    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

impl IChannelAdapter for WebChannel {
    /// A live or recently disconnected client, or an id of the shape this channel mints.
    fn claims_chat_id(&self, chat_id: &str) -> Option<bool> {
        Some(
            self.0.clients.borrow().contains_key(chat_id)
                || self.0.recently_disconnected.borrow().contains_key(chat_id)
                || is_uuid(chat_id),
        )
    }

    fn client_count(&self) -> Option<usize> {
        Some(self.0.clients.borrow().len())
    }

    fn set_post_setup_bootstrap_handler(&self, handler: Option<PostSetupBootstrapHandler>) {
        *self.0.post_setup_handler.borrow_mut() = handler;
        self.0.post_setup_consumed.set(false);
    }

    fn set_task_owner_resolver(&self, resolver: TaskOwnerResolver) {
        *self.0.task_owner_resolver.borrow_mut() = Some(resolver);
    }

    fn set_workspace_bus_emitter(&self, emitter: Option<WorkspaceBusEmitter>) {
        *self.0.workspace_bus_emitter.borrow_mut() = emitter;
    }

    fn set_feedback_handler(&self, port: Option<Rc<dyn ResponseFeedbackPort>>) {
        *self.0.feedback_port.borrow_mut() = port;
    }

    fn instance_standing_of(&self, caller: &ChatCaller) -> Option<InstanceStanding> {
        self.standing_of(caller)
    }
}

#[cfg(test)]
mod tests {
    use super::{Env, tmpdir};

    #[cfg(windows)]
    #[test]
    fn the_temporary_folder_is_temp_then_tmp_then_the_systems() {
        let of = |entries: &[(&str, &str)]| {
            let pair = |(name, dir): &(&str, &str)| ((*name).to_owned(), (*dir).to_owned());
            tmpdir(&entries.iter().map(pair).collect::<Env>())
        };
        assert_eq!(
            of(&[("TMPDIR", "X:\\z"), ("TMP", "X:\\y"), ("Temp", "X:\\x\\")]),
            "X:\\x"
        );
        assert_eq!(of(&[("TMPDIR", "X:\\z"), ("TMP", "X:\\")]), "X:\\");
        assert_eq!(of(&[("SYSTEMROOT", "X:\\W")]), "X:\\W\\temp");
    }

    #[cfg(unix)]
    #[test]
    fn the_temporary_folder_is_the_first_name_that_says_one() {
        let of = |entries: &[(&str, &str)]| {
            let pair = |(name, dir): &(&str, &str)| ((*name).to_owned(), (*dir).to_owned());
            tmpdir(&entries.iter().map(pair).collect::<Env>())
        };
        assert_eq!(of(&[]), "/tmp");
        assert_eq!(of(&[("TMPDIR", "/x/"), ("TMP", "/y")]), "/x");
        assert_eq!(of(&[("TMPDIR", ""), ("TMP", "/y"), ("TEMP", "/z")]), "/y");
        assert_eq!(of(&[("TEMP", "/z")]), "/z");
        assert_eq!(of(&[("TMPDIR", "/")]), "/");
    }
}
