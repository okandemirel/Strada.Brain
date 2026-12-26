//! `HTTPReceiver` of `@slack/bolt` 4.6.0: `POST /slack/events`, the request signature, the
//! URL verification and the three second wait for an acknowledgement.

use std::cell::{Cell, RefCell};
use std::convert::Infallible;
use std::rc::Rc;

use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{CONTENT_TYPE, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use sb_js::json::{self, Object, Value};
use sb_rt::{AbortController, AbortReason, Task, abortable, date_now, set_timeout, start};
use sha2::{Digest, Sha256};

use super::encode::parse_form;
use super::{Ack, Call, ListenOptions, SlackError, member};

const ENDPOINT: &str = "/slack/events";
const UNHANDLED_REQUEST_TIMEOUT_MS: f64 = 3001.0;

/// One verified request.
pub struct ReceivedEvent {
    pub body: Value,
    pub ack: Ack,
}

pub type OnEvent = Rc<dyn Fn(ReceivedEvent) -> Task<()>>;

struct Server {
    /// Stops the accept loop.
    closing: AbortController,
    /// Connections being served.
    open: Cell<usize>,
    stopped: RefCell<Option<Call<()>>>,
}

impl Server {
    fn settle_when_idle(&self) {
        if self.closing.signal().aborted()
            && self.open.get() == 0
            && let Some(stopped) = self.stopped.borrow_mut().take()
        {
            stopped.settle(Ok(()));
        }
    }
}

struct Inner {
    signing_secret: String,
    port: Option<f64>,
    on_event: OnEvent,
    server: RefCell<Option<Rc<Server>>>,
}

/// `HTTPReceiver`. Clones are the same receiver.
#[derive(Clone)]
pub struct HttpReceiver(Rc<Inner>);

impl HttpReceiver {
    pub fn new(signing_secret: String, port: Option<f64>, on_event: OnEvent) -> Self {
        Self(Rc::new(Inner {
            signing_secret,
            port,
            on_event,
            server: RefCell::default(),
        }))
    }

    /// `start(portOrListenOptions)`.
    pub fn start(&self, listen: Option<ListenOptions>) -> Call<()> {
        let started: Call<()> = Task::pending();
        if self.0.server.borrow().is_some() {
            started.settle(Err(SlackError::coded(
                "The receiver cannot be started because it was already started.",
                "slack_bolt_receiver_inconsistent_state_error",
            )));
            return started;
        }
        let server = Rc::new(Server {
            closing: AbortController::new(),
            open: Cell::new(0),
            stopped: RefCell::default(),
        });
        *self.0.server.borrow_mut() = Some(server.clone());
        let (port, host) = match listen {
            Some(listen) => (listen.port, Some(listen.host)),
            None => (self.0.port.unwrap_or(3000.0), None),
        };
        let this = self.clone();
        let done = started.clone();
        drop(start(
            async move { this.listen(server, port, host, done).await },
        ));
        started
    }

    async fn listen(self, server: Rc<Server>, port: f64, host: Option<String>, started: Call<()>) {
        let address = host.clone().unwrap_or_else(|| "::".to_owned());
        // Ports reach here already checked against 1-65535.
        let number = port as u16;
        let listener = match tokio::net::TcpListener::bind((address.as_str(), number)).await {
            Ok(listener) => listener,
            Err(error) => {
                let reason = match error.kind() {
                    std::io::ErrorKind::AddrInUse => "EADDRINUSE: address already in use",
                    std::io::ErrorKind::AddrNotAvailable => "EADDRNOTAVAIL: address not available",
                    std::io::ErrorKind::PermissionDenied => "EACCES: permission denied",
                    _ => {
                        started.settle(Err(SlackError::new(format!(
                            "getaddrinfo ENOTFOUND {address}"
                        ))));
                        return;
                    }
                };
                started.settle(Err(SlackError::new(format!(
                    "listen {reason} {address}:{number}"
                ))));
                return;
            }
        };
        started.settle(Ok(()));
        let signal = server.closing.signal();
        loop {
            let Ok(Ok((stream, _))) = abortable(listener.accept(), signal).await else {
                if signal.aborted() {
                    break;
                }
                continue;
            };
            let this = self.clone();
            let server = server.clone();
            server.open.set(server.open.get() + 1);
            drop(start(async move {
                this.serve(&server, stream).await;
                server.open.set(server.open.get() - 1);
                server.settle_when_idle();
            }));
        }
        drop(listener);
        server.settle_when_idle();
    }

    async fn serve(&self, server: &Server, stream: tokio::net::TcpStream) {
        let this = self.clone();
        let service = service_fn(move |request| {
            let this = this.clone();
            async move { Ok::<_, Infallible>(this.handle(request).await) }
        });
        let mut connection =
            std::pin::pin!(http1::Builder::new().serve_connection(TokioIo::new(stream), service));
        let signal = server.closing.signal();
        if abortable(connection.as_mut(), signal).await.is_err() {
            connection.as_mut().graceful_shutdown();
            let _ = connection.await;
        }
    }

    /// `stop()`: no more connections, settled once the open ones end.
    pub fn stop(&self) -> Call<()> {
        let stopped: Call<()> = Task::pending();
        let Some(server) = self.0.server.borrow_mut().take() else {
            stopped.settle(Err(SlackError::coded(
                "The receiver cannot be stopped because it was not started.",
                "slack_bolt_receiver_inconsistent_state_error",
            )));
            return stopped;
        };
        *server.stopped.borrow_mut() = Some(stopped.clone());
        server.closing.abort(AbortReason::Aborted);
        stopped
    }

    async fn handle(&self, request: Request<Incoming>) -> Response<Full<Bytes>> {
        if request.method() != Method::POST || request.uri().path() != ENDPOINT {
            return empty(StatusCode::NOT_FOUND);
        }
        let header = |name: &str| {
            request
                .headers()
                .get(name)
                .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        };
        let signature = header("x-slack-signature");
        let timestamp = header("x-slack-request-timestamp");
        let content_type = header("content-type");
        let Ok(raw) = request.into_body().collect().await else {
            return empty(StatusCode::UNAUTHORIZED);
        };
        let raw = String::from_utf8_lossy(&raw.to_bytes()).into_owned();
        let is_form = content_type.as_deref() == Some("application/x-www-form-urlencoded");
        let ssl_check = is_form && parse_form(&raw).get("ssl_check").is_some();
        if !ssl_check && !self.verified(signature.as_deref(), timestamp.as_deref(), &raw) {
            return empty(StatusCode::UNAUTHORIZED);
        }
        let Some(body) = parse_body(&raw, is_form) else {
            return empty(StatusCode::BAD_REQUEST);
        };
        if body.get("ssl_check").is_some() {
            return empty(StatusCode::OK);
        }
        if member(&body, "type")
            .as_str()
            .is_some_and(|t| *t == "url_verification")
        {
            let mut answer = Object::new();
            answer.insert("challenge", member(&body, "challenge").clone());
            return content(&Value::Object(answer));
        }
        self.deliver(body).await
    }

    /// Hands the event to the app and answers with its first `ack`, or with 404.
    async fn deliver(&self, body: Value) -> Response<Full<Bytes>> {
        let answer: Task<Option<Value>> = Task::pending();
        let acked = Rc::new(Cell::new(false));
        let timer = {
            let answer = answer.clone();
            set_timeout(UNHANDLED_REQUEST_TIMEOUT_MS, move || answer.settle(None))
        };
        let ack: Ack = {
            let answer = answer.clone();
            Rc::new(move |response| {
                let done: Call<()> = Task::pending();
                if acked.replace(true) {
                    done.settle(Err(SlackError::coded(
                        "The receiver's `ack` function was called multiple times.",
                        "slack_bolt_receiver_ack_multiple_error",
                    )));
                } else {
                    timer.clear();
                    answer.settle(Some(response));
                    done.settle(Ok(()));
                }
                done
            })
        };
        drop((self.0.on_event)(ReceivedEvent { body, ack }));
        match answer.await {
            Some(response) => content(&response),
            None => empty(StatusCode::NOT_FOUND),
        }
    }

    /// `verifySlackRequest`.
    fn verified(&self, signature: Option<&str>, timestamp: Option<&str>, body: &str) -> bool {
        let (Some(signature), Some(timestamp)) = (signature, timestamp) else {
            return false;
        };
        let seconds = sb_js::number::to_number(timestamp);
        let five_minutes_ago = (date_now() / 1000.0).floor() - 60.0 * 5.0;
        if seconds.is_nan() || seconds < five_minutes_ago {
            return false;
        }
        let base = format!("v0:{}:{body}", sb_js::number::number_to_string(seconds));
        signature == format!("v0={}", hmac_hex(self.0.signing_secret.as_bytes(), &base))
    }
}

/// HMAC-SHA256 of `message`, in hex.
fn hmac_hex(key: &[u8], message: &str) -> String {
    let mut block = [0u8; 64];
    if key.len() > block.len() {
        for (slot, byte) in block.iter_mut().zip(Sha256::digest(key)) {
            *slot = byte;
        }
    } else {
        for (slot, byte) in block.iter_mut().zip(key) {
            *slot = *byte;
        }
    }
    let inner = Sha256::new()
        .chain_update(block.map(|b| b ^ 0x36))
        .chain_update(message.as_bytes())
        .finalize();
    let outer = Sha256::new()
        .chain_update(block.map(|b| b ^ 0x5c))
        .chain_update(inner)
        .finalize();
    outer.iter().map(|b| format!("{b:02x}")).collect()
}

/// The body as the receiver parses it; `None` where the parse throws.
fn parse_body(raw: &str, is_form: bool) -> Option<Value> {
    if is_form {
        let form = parse_form(raw);
        return match form.get("payload").and_then(Value::as_str) {
            Some(payload) => json::parse(&payload.to_string_lossy()).ok(),
            None => Some(form),
        };
    }
    json::parse(raw).ok()
}

fn empty(status: StatusCode) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::new()));
    *response.status_mut() = status;
    response
}

/// `buildContentResponse`.
fn content(body: &Value) -> Response<Full<Bytes>> {
    let text = match body {
        Value::Undefined | Value::Null | Value::Bool(false) => String::new(),
        Value::String(text) => text.to_string_lossy(),
        other => {
            let json = json::stringify(other).unwrap_or_default();
            let mut response = Response::new(Full::new(Bytes::from(json)));
            response
                .headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            return response;
        }
    };
    Response::new(Full::new(Bytes::from(text)))
}
