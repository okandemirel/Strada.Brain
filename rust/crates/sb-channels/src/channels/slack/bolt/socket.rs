//! `SocketModeClient` and `SlackWebSocket` of `@slack/socket-mode` 2.0.5: the WebSocket URL from
//! `apps.connections.open`, the handshake, pings, reconnects and acknowledgements.

use std::cell::RefCell;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use futures_util::{SinkExt, StreamExt};
use sb_js::json::{self, Object, Value};
use sb_net::common::env_proxy::EnvProxyAgent;
use sb_net::net::{IoStream, TlsTrust};
use sb_rt::{
    AbortController, AbortReason, Task, Thrown, TimerHandle, abortable, date_now, detach,
    set_interval, set_timeout, sleep, start,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::error::ProtocolError;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Error as SocketError, Message};

use super::console::{self, Level, RECEIVER};
use super::dial;
use super::value::read;
use super::web::WebClient;
use super::{Call, SlackError, member};

const CLIENT_PING_TIMEOUT_MS: f64 = 5000.0;
const SERVER_PING_TIMEOUT_MS: f64 = 30000.0;
/// `ws`'s wait for the other side's close frame.
const CLOSE_TIMEOUT_MS: f64 = 30000.0;

const UNRECOVERABLE: [&str; 5] = [
    "not_authed",
    "invalid_auth",
    "account_inactive",
    "user_removed_from_team",
    "team_disabled",
];

/// A rejection nobody handles.
fn unhandled(error: SlackError) {
    detach("the Socket Mode client", async move {
        Err(Thrown(error.message))
    });
}

/// `ws`'s `maxPayload`.
const MAX_PAYLOAD: usize = 100 * 1024 * 1024;

/// One envelope from Slack.
pub struct Envelope {
    pub body: Value,
    /// `ack(response)`.
    pub ack: Rc<dyn Fn(Value) -> Call<()>>,
}

pub type OnEnvelope = Rc<dyn Fn(Envelope)>;

/// A socket to the host of a `ws:` or `wss:` URL.
struct Stream(Box<dyn FnStream>);

/// A stream the WebSocket can own.
trait FnStream: IoStream {}
impl<T: IoStream> FnStream for T {}

/// The proxy agent's shared socket, as a stream of its own.
struct Shared(sb_net::common::env_proxy::AgentSocket);

impl AsyncRead for Shared {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut **self.0.borrow_mut()).poll_read(cx, buf)
    }
}

impl AsyncWrite for Shared {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut **self.0.borrow_mut()).poll_write(cx, buf)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut **self.0.borrow_mut()).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut **self.0.borrow_mut()).poll_shutdown(cx)
    }
}

async fn open_stream(url: &str, agent: Option<&EnvProxyAgent>) -> Result<Stream, String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| format!("Invalid URL: {url}"))?;
    let secure = parsed.scheme() == "wss" || parsed.scheme() == "https";
    let host = parsed.host_str().unwrap_or_default().to_owned();
    let port = parsed.port_or_known_default().unwrap_or(443);
    if let (Some(agent), true) = (agent, secure) {
        let socket = agent
            .connect(host, port, None, TlsTrust::default())
            .await
            .map_err(|e| e.to_string())?;
        return Ok(Stream(Box::new(Shared(socket))));
    }
    let bare = host.trim_matches(['[', ']']);
    let found = dial::lookup(bare, port)
        .await
        .ok_or_else(|| format!("getaddrinfo ENOTFOUND {bare}"))?;
    let tcp = dial::connect(found, port, None)
        .await
        .map_err(|mut failed| match failed.len() {
            1 => failed.remove(0),
            // Node's `AggregateError` of several has no message.
            _ => String::new(),
        })?;
    if !secure {
        return Ok(Stream(Box::new(tcp)));
    }
    let config = super::tls::client_config().map_err(|e| e.message)?;
    let name = rustls_pki_types::ServerName::try_from(host.clone()).map_err(|e| e.to_string())?;
    let tls = tokio_rustls::TlsConnector::from(std::sync::Arc::new(config))
        .connect(name, tcp)
        .await
        .map_err(|e| match sb_net::net::request_fault(&e, &host, true) {
            Some((message, _)) => message,
            None => e.to_string(),
        })?;
    Ok(Stream(Box::new(tls)))
}

/// What `ws` says of a socket's failure; nothing where it only ends.
fn ws_message(error: &SocketError) -> Option<String> {
    let invalid = |what: &str| Some(format!("Invalid WebSocket frame: {what}"));
    match error {
        SocketError::Http(response) => Some(format!(
            "Unexpected server response: {}",
            response.status().as_u16()
        )),
        SocketError::Protocol(ProtocolError::ResetWithoutClosingHandshake) => None,
        SocketError::Protocol(ProtocolError::HandshakeIncomplete) => {
            Some("socket hang up".to_owned())
        }
        SocketError::Protocol(ProtocolError::NonZeroReservedBits) => {
            invalid("RSV2 and RSV3 must be clear")
        }
        SocketError::Protocol(ProtocolError::InvalidOpcode(code)) => {
            invalid(&format!("invalid opcode {code}"))
        }
        SocketError::Protocol(ProtocolError::MaskedFrameFromServer) => {
            invalid("MASK must be clear")
        }
        SocketError::Protocol(ProtocolError::FragmentedControlFrame) => invalid("FIN must be set"),
        SocketError::Utf8(_) => invalid("invalid UTF-8 sequence"),
        SocketError::Capacity(_) => Some("Max payload size exceeded".to_owned()),
        SocketError::Io(error) => match error.kind() {
            std::io::ErrorKind::ConnectionReset => Some("read ECONNRESET".to_owned()),
            std::io::ErrorKind::BrokenPipe => Some("write EPIPE".to_owned()),
            std::io::ErrorKind::UnexpectedEof => None,
            _ => Some(error.to_string()),
        },
        SocketError::ConnectionClosed | SocketError::AlreadyClosed => None,
        other => Some(other.to_string()),
    }
}

/// The connection under way.
struct Link {
    generation: u64,
    /// The name of the socket's logger.
    logger: Rc<str>,
    writer: Option<UnboundedSender<Message>>,
    /// Ends the read of a socket whose close is not answered.
    drop_socket: AbortController,
    ping_interval: Option<TimerHandle>,
    ping_timeout: Option<TimerHandle>,
    close_timeout: Option<TimerHandle>,
    last_pong: Option<f64>,
    unanswered: u32,
    /// A close frame was sent or received: nothing more is sent.
    closing: bool,
}

#[derive(Default)]
struct State {
    link: Option<Link>,
    generation: u64,
    /// `this.websocket` has been made.
    started: bool,
    shutting_down: bool,
    failures: u32,
    /// The promise of the first `start()`, until `hello`.
    connected: Option<Task<Result<(), SlackError>>>,
}

struct Inner {
    /// The name of the client's logger.
    logger: String,
    web: WebClient,
    agent: Option<EnvProxyAgent>,
    on_envelope: OnEnvelope,
    state: RefCell<State>,
}

/// `SocketModeClient`. Clones are the same client.
#[derive(Clone)]
pub struct SocketModeClient(Rc<Inner>);

impl SocketModeClient {
    /// `web` carries the app token and the client's own retry policy.
    pub fn new(web: WebClient, agent: Option<EnvProxyAgent>, on_envelope: OnEnvelope) -> Self {
        Self(Rc::new(Inner {
            logger: console::socket_mode_name("SocketModeClient"),
            web,
            agent,
            on_envelope,
            state: RefCell::default(),
        }))
    }

    /// `start()`: settles at the first `hello`, or with the error no retry helps.
    pub fn start(&self) -> Call<()> {
        let connected: Call<()> = Task::pending();
        {
            let mut state = self.0.state.borrow_mut();
            state.shutting_down = false;
            state.connected = Some(connected.clone());
        }
        let this = self.clone();
        let promise = connected.clone();
        drop(start(async move {
            match start(this.clone().retrieve_url()).await {
                Ok(url) => this.run(url).await,
                Err(error) => promise.settle(Err(error)),
            }
        }));
        connected
    }

    /// `disconnect()`, which the receiver does not wait for.
    pub fn disconnect(&self) {
        let waiting = {
            let mut state = self.0.state.borrow_mut();
            state.shutting_down = true;
            // Between two connections there is nothing to wait for: a `start()` still waiting for
            // its `hello` fails at once.
            if state.started && state.link.is_none() {
                state.connected.take()
            } else {
                None
            }
        };
        if let Some(waiting) = waiting {
            waiting.settle(Err(SlackError::new("undefined")));
        }
        self.close_socket();
    }

    /// Waits before another attempt; the client that shuts down never goes on.
    async fn back_off(&self) {
        let failures = {
            let mut state = self.0.state.borrow_mut();
            state.failures += 1;
            state.failures
        };
        sleep(CLIENT_PING_TIMEOUT_MS * f64::from(failures)).await;
        if self.0.state.borrow().shutting_down {
            std::future::pending::<()>().await;
        }
    }

    /// `this.logger.error`.
    fn complain(&self, text: &str) {
        console::line(Level::Error, &self.0.logger, text);
    }

    /// A `ws` error: the socket's own line and the one of the client's `error` event.
    fn socket_failed(&self, logger: &str, message: &str) {
        let text = format!("WebSocket error occurred: {message}");
        console::line(Level::Error, logger, &text);
        let shown = match message {
            "" => "Error".to_owned(),
            message => format!("Error: {message}"),
        };
        self.complain(&format!("WebSocket error! {shown}"));
    }

    /// `retrieveWSSURL`.
    async fn retrieve_url(self) -> Result<String, SlackError> {
        loop {
            let answered = self
                .0
                .web
                .call_promise("apps.connections.open", Value::Object(Object::new()))
                .await;
            let error = match answered {
                Ok(response) => {
                    let url = member(&response, "url")
                        .as_str()
                        .map(|u| u.to_string_lossy())
                        .filter(|u| !u.is_empty());
                    match url {
                        Some(url) => {
                            self.0.state.borrow_mut().failures = 0;
                            return Ok(url);
                        }
                        None => {
                            let message = "apps.connections.open did not return a URL! (response: [object Object])";
                            self.complain(message);
                            SlackError::new(message)
                        }
                    }
                }
                Err(error) => error,
            };
            self.complain(&format!(
                "Failed to retrieve a new WSS URL (error: Error: {})",
                error.message
            ));
            let unrecoverable = match error.code.as_deref() {
                Some("slack_webapi_platform_error") => UNRECOVERABLE
                    .iter()
                    .any(|u| error.message == format!("An API error occurred: {u}")),
                Some("slack_webapi_request_error" | "slack_webapi_http_error") => true,
                _ => false,
            };
            if unrecoverable {
                return Err(error);
            }
            self.back_off().await;
        }
    }

    /// One connection after another until the client is told to stop.
    async fn run(self, mut url: String) {
        loop {
            self.connection(url).await;
            if self.0.state.borrow().shutting_down {
                if let Some(waiting) = self.0.state.borrow_mut().connected.take() {
                    waiting.settle(Err(SlackError::new("undefined")));
                }
                return;
            }
            self.back_off().await;
            match start(self.clone().retrieve_url()).await {
                Ok(next) => url = next,
                // The reconnect's own promise rejects; nobody holds it.
                Err(error) => {
                    unhandled(error);
                    return;
                }
            }
        }
    }

    /// Opens the socket and reads it to its end.
    async fn connection(&self, url: String) {
        let drop_socket = AbortController::new();
        let logger: Rc<str> = console::socket_mode_name("SlackWebSocket").into();
        let generation = {
            let mut state = self.0.state.borrow_mut();
            state.generation += 1;
            state.started = true;
            state.link = Some(Link {
                generation: state.generation,
                logger: logger.clone(),
                writer: None,
                drop_socket: drop_socket.clone(),
                ping_interval: None,
                ping_timeout: None,
                close_timeout: None,
                last_pong: None,
                unanswered: 0,
                closing: false,
            });
            state.generation
        };
        let this = self.clone();
        let _ = abortable(
            async move { this.read(url, generation, logger).await },
            drop_socket.signal(),
        )
        .await;
        let link = self.0.state.borrow_mut().link.take();
        if let Some(link) = link {
            for timer in [link.ping_interval, link.ping_timeout, link.close_timeout]
                .into_iter()
                .flatten()
            {
                timer.clear();
            }
        }
    }

    async fn read(&self, url: String, generation: u64, logger: Rc<str>) {
        let stream = match open_stream(&url, self.0.agent.as_ref()).await {
            Ok(stream) => stream,
            Err(message) => return self.socket_failed(&logger, &message),
        };
        let Ok(request) = url.as_str().into_client_request() else {
            return;
        };
        let limits = WebSocketConfig::default()
            .max_message_size(Some(MAX_PAYLOAD))
            .max_frame_size(Some(MAX_PAYLOAD));
        let opened =
            tokio_tungstenite::client_async_with_config(request, stream.0, Some(limits)).await;
        let socket = match opened {
            Ok((socket, _)) => socket,
            Err(error) => {
                if let Some(message) = ws_message(&error) {
                    self.socket_failed(&logger, &message);
                }
                return;
            }
        };
        let (mut sink, mut source) = socket.split();
        let (writer, mut queued) = unbounded_channel::<Message>();
        let this = self.clone();
        drop(start(async move {
            while let Some(message) = queued.recv().await {
                let data = matches!(message, Message::Text(_));
                if let Err(error) = sink.send(message).await {
                    if data && let Some(why) = ws_message(&error) {
                        this.complain(&format!(
                            "Failed to send a WebSocket message (error: Error: {why})"
                        ));
                    }
                    break;
                }
            }
        }));
        self.with_link(generation, |link| link.writer = Some(writer));
        self.monitor_pings(generation, &logger);

        while let Some(received) = source.next().await {
            let message = match received {
                Ok(message) => message,
                Err(error) => {
                    if let Some(why) = ws_message(&error) {
                        self.socket_failed(&logger, &why);
                    }
                    break;
                }
            };
            match message {
                Message::Text(text) => self.receive(text.as_str()),
                Message::Ping(_) => self.expect_ping(generation, &logger),
                Message::Pong(_) => {
                    self.with_link(generation, |link| link.last_pong = Some(date_now()));
                }
                Message::Close(_) => self.with_link(generation, |link| link.closing = true),
                _ => {}
            }
        }
    }

    fn with_link(&self, generation: u64, then: impl FnOnce(&mut Link)) {
        let mut state = self.0.state.borrow_mut();
        if let Some(link) = state.link.as_mut().filter(|l| l.generation == generation) {
            then(link);
        }
    }

    /// Sends a close frame; a socket that does not answer it is dropped.
    fn close_socket(&self) {
        let mut state = self.0.state.borrow_mut();
        let Some(link) = state.link.as_mut() else {
            return;
        };
        link.closing = true;
        match &link.writer {
            Some(writer) => {
                let _ = writer.send(Message::Close(Some(CloseFrame {
                    code: CloseCode::Normal,
                    reason: "".into(),
                })));
                if link.close_timeout.is_none() {
                    let dropper = link.drop_socket.clone();
                    link.close_timeout = Some(set_timeout(CLOSE_TIMEOUT_MS, move || {
                        dropper.abort(AbortReason::TimedOut);
                    }));
                }
            }
            None => {
                let logger = link.logger.clone();
                link.drop_socket.abort(AbortReason::Aborted);
                drop(state);
                self.socket_failed(
                    &logger,
                    "WebSocket was closed before the connection was established",
                );
            }
        }
    }

    /// `monitorPingToSlack`.
    fn monitor_pings(&self, generation: u64, logger: &Rc<str>) {
        let this = self.clone();
        let logger = logger.clone();
        let interval = set_interval(CLIENT_PING_TIMEOUT_MS / 3.0, move || {
            let now = date_now();
            let mut invalid = false;
            this.with_link(generation, |link| {
                if let Some(writer) = &link.writer {
                    let text = format!(
                        "Ping from client ({})",
                        sb_js::number::number_to_string(now)
                    );
                    let _ = writer.send(Message::Ping(text.into_bytes().into()));
                }
                match link.last_pong {
                    None => {
                        link.unanswered += 1;
                        invalid = link.unanswered > 3;
                    }
                    Some(pong) => {
                        link.unanswered = 0;
                        invalid = now - pong > CLIENT_PING_TIMEOUT_MS;
                    }
                }
            });
            if invalid {
                console::line(
                    Level::Warn,
                    &logger,
                    "A pong wasn't received from the server before the timeout of 5000ms!",
                );
                this.close_socket();
            }
        });
        self.with_link(generation, |link| link.ping_interval = Some(interval));
    }

    /// The server's next ping is due within 30 seconds.
    fn expect_ping(&self, generation: u64, logger: &Rc<str>) {
        let (this, logger) = (self.clone(), logger.clone());
        let timer = set_timeout(SERVER_PING_TIMEOUT_MS, move || {
            console::line(
                Level::Warn,
                &logger,
                "A ping wasn't received from the server before the timeout of 30000ms!",
            );
            this.close_socket();
        });
        self.with_link(generation, |link| {
            if let Some(old) = link.ping_timeout.replace(timer) {
                old.clear();
            }
        });
    }

    /// `onWebSocketMessage`.
    fn receive(&self, payload: &str) {
        let Ok(event) = json::parse(payload) else {
            return;
        };
        let read_type = read(&event, "type").and_then(|kind| {
            if kind.as_str().is_some_and(|k| *k == "events_api") {
                read(read(member(&event, "payload"), "event")?, "type")?;
            }
            Ok(kind.as_str())
        });
        let kind = match read_type {
            Ok(kind) => kind,
            // Thrown in an `async` listener.
            Err(error) => return unhandled(error),
        };
        if kind.is_some_and(|k| *k == "hello") {
            if let Some(waiting) = self.0.state.borrow_mut().connected.take() {
                waiting.settle(Ok(()));
            }
            return;
        }
        if kind.is_some_and(|k| *k == "disconnect") {
            self.close_socket();
            return;
        }
        let envelope_id = member(&event, "envelope_id").clone();
        let this = self.clone();
        let ack: Rc<dyn Fn(Value) -> Call<()>> = {
            let acked = Rc::new(std::cell::Cell::new(false));
            Rc::new(move |response| {
                let done: Call<()> = Task::pending();
                // A second `ack` is ignored.
                if acked.replace(true) {
                    console::line(
                        Level::Warn,
                        RECEIVER,
                        "ack() has already been called. Additional calls will be ignored and may lead to errors in other receivers.",
                    );
                    done.settle(Ok(()));
                } else {
                    done.settle(this.send(&envelope_id, response));
                }
                done
            })
        };
        (self.0.on_envelope)(Envelope {
            body: member(&event, "payload").clone(),
            ack,
        });
    }

    /// `send(envelopeId, body)`.
    fn send(&self, envelope_id: &Value, body: Value) -> Result<(), SlackError> {
        let state = self.0.state.borrow();
        let refused = |why: &str| {
            let message = format!("Failed to send a WebSocket message as the client is {why}");
            SlackError::coded(message, "slack_socket_mode_no_reply_received_error")
        };
        if !state.started {
            self.complain("Failed to send a message as the client is not connected");
            return Err(refused("not connected"));
        }
        let not_ready = || {
            self.complain("Failed to send a message as the client has no active connection");
            refused("not ready")
        };
        let writer = state
            .link
            .as_ref()
            .filter(|l| !l.closing)
            .and_then(|l| l.writer.as_ref())
            .ok_or_else(not_ready)?;
        let payload = match &body {
            Value::String(text) => {
                let mut wrapped = Object::new();
                wrapped.insert("text", text.clone());
                Value::Object(wrapped)
            }
            Value::Object(object) => Value::Object(object.clone()),
            Value::Array(items) => Value::Object(
                (0..)
                    .zip(items)
                    .map(|(i, item): (u32, _)| (i.to_string(), item.clone()))
                    .collect(),
            ),
            _ => Value::Object(Object::new()),
        };
        let mut message = Object::new();
        message.insert("envelope_id", envelope_id.clone());
        message.insert("payload", payload);
        let text = json::stringify(&Value::Object(message))
            .map_err(|e| SlackError::new(e.message.to_string()))?;
        writer
            .send(Message::Text(text.into()))
            .map_err(|_| not_ready())
    }
}
