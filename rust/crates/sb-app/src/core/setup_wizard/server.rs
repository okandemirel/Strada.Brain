//! The HTTP server: Node's `http.createServer` as the wizard uses it, and the routes.

use std::cell::{Cell, RefCell};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use http_body_util::BodyExt;
use hyper::body::{Body, Bytes, Frame, Incoming};
use hyper::header::{CONNECTION, CONTENT_LENGTH, EXPECT, HOST, HeaderValue};
use hyper::http::request::Parts;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode, Version};
use hyper_util::rt::TokioIo;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_js::number::number_to_string;
use sb_js::uri::SearchParams;
use sb_rt::{
    AbortController, AbortReason, AbortSignal, Task, TimerHandle, abortable, date_now, set_timeout,
    start,
};
use sb_security::security::host_validation::{
    HostCheckOptions, HostRefusalResponse, is_allowed_host_header, reject_disallowed_host,
};
use sb_values::common::setup_contract::SETUP_QUERY_PARAM;

use super::SetupWizard;
use super::env_lines::{read_existing_budget_setting, read_existing_daemon_setting};
use super::handoff::status_value;

const SETUP_HOST: &str = "127.0.0.1";
/// The most a request body may hold.
const MAX_BODY: usize = 64 * 1024;

const SECURITY_HEADERS: [(&str, &str); 4] = [
    ("x-content-type-options", "nosniff"),
    ("x-frame-options", "DENY"),
    ("referrer-policy", "no-referrer"),
    (
        "content-security-policy",
        "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none';",
    ),
];

pub fn build_setup_ready_url(port: u16) -> String {
    format!("http://{SETUP_HOST}:{port}/")
}

/// `cache_bust` is the time of the call when absent.
pub fn build_setup_access_url(port: u16, cache_bust: Option<f64>) -> String {
    let params = SearchParams::from_pairs([
        (SETUP_QUERY_PARAM, "1".to_owned()),
        ("t", number_to_string(cache_bust.unwrap_or_else(date_now))),
    ]);
    format!("{}?{params}", build_setup_ready_url(port))
}

/// What the original's outer `catch` takes: the request gets a 500.
#[derive(Clone, Copy, Debug)]
pub(super) enum InternalError {
    Thrown,
    /// The request is ended with no answer at all.
    BodyTooLarge,
}

impl From<sb_js::JsError> for InternalError {
    fn from(_: sb_js::JsError) -> Self {
        InternalError::Thrown
    }
}

/// What a request is answered with.
#[derive(Clone)]
pub(super) struct Answer {
    status: u16,
    /// Besides the security headers.
    headers: Vec<(&'static str, &'static str)>,
    body: Vec<u8>,
}

impl Answer {
    pub(super) fn plain(status: u16, body: &str) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
        }
    }

    /// A `200` nothing may keep.
    pub(super) fn content(content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status: 200,
            headers: vec![
                ("content-type", content_type),
                ("cache-control", "no-store"),
            ],
            body,
        }
    }

    /// `this.json(res, status, data)`.
    pub(super) fn json(status: u16, data: &Value) -> Self {
        Self {
            status,
            headers: vec![("content-type", "application/json")],
            // Only nesting past the limit of parsed JSON fails, and no answer has any.
            body: json::stringify(data).ok().unwrap_or_default().into_bytes(),
        }
    }

    fn uncached(mut self) -> Self {
        self.headers.push(("cache-control", "no-store"));
        self
    }

    /// `{ success: false, error }`.
    pub(super) fn refusal(status: u16, error: &str) -> Self {
        Self::refusal_js(status, JsString::from(error))
    }

    pub(super) fn refusal_js(status: u16, error: JsString) -> Self {
        let mut out = Object::new();
        out.insert("success", Value::Bool(false));
        out.insert("error", Value::from(error));
        Self::json(status, &Value::Object(out))
    }

    fn response(self) -> Response<Chunked> {
        let mut response = Response::new(Chunked::of(self.body));
        *response.status_mut() =
            StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let headers = response.headers_mut();
        for (name, value) in SECURITY_HEADERS.into_iter().chain(self.headers) {
            headers.insert(name, HeaderValue::from_static(value));
        }
        response
    }
}

/// A body of no stated length, which Node sends in chunks: the headers are written before the
/// handler ends the response.
struct Chunked(Option<Bytes>);

impl Chunked {
    fn of(body: Vec<u8>) -> Self {
        Self((!body.is_empty()).then(|| Bytes::from(body)))
    }
}

impl Body for Chunked {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        Poll::Ready(self.0.take().map(|data| Ok(Frame::data(data))))
    }
}

/// What Node says about a connection it keeps.
fn keep_alive(response: &mut Response<Chunked>) {
    let headers = response.headers_mut();
    headers.insert(CONNECTION, HeaderValue::from_static("keep-alive"));
    headers.insert("keep-alive", HeaderValue::from_static("timeout=5"));
}

/// The methods Node's parser knows. Any other is no request.
const METHODS: [&str; 35] = [
    "ACL",
    "BIND",
    "CHECKOUT",
    "CONNECT",
    "COPY",
    "DELETE",
    "GET",
    "HEAD",
    "LINK",
    "LOCK",
    "M-SEARCH",
    "MERGE",
    "MKACTIVITY",
    "MKCALENDAR",
    "MKCOL",
    "MOVE",
    "NOTIFY",
    "OPTIONS",
    "PATCH",
    "POST",
    "PROPFIND",
    "PROPPATCH",
    "PURGE",
    "PUT",
    "QUERY",
    "REBIND",
    "REPORT",
    "SEARCH",
    "SOURCE",
    "SUBSCRIBE",
    "TRACE",
    "UNBIND",
    "UNLINK",
    "UNLOCK",
    "UNSUBSCRIBE",
];

/// The most the head of a request may hold, as Node's `maxHeaderSize`.
const MAX_HEAD: usize = 16 * 1024;
/// Node refuses no number of headers which that much holds.
const MAX_HEADERS: usize = MAX_HEAD / 4;

/// Node's own answer to what it does not hand to the handler.
fn bare(status: StatusCode) -> Response<Chunked> {
    let mut response = Response::new(Chunked(None));
    *response.status_mut() = status;
    response
}

/// Whether the client expects `100 Continue`: Node's `/(?:^|\W)100-continue(?:$|\W)/i`.
fn expects_continue(expect: &str) -> bool {
    let expect = expect.to_ascii_lowercase();
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut from = expect.as_str();
    let mut before = None;
    while let Some((left, right)) = from.split_once("100-continue") {
        let last = left.chars().next_back().or(before);
        if !last.is_some_and(word) && !right.chars().next().is_some_and(word) {
            return true;
        }
        before = Some('e');
        from = right;
    }
    false
}

/// Node's `keepAliveTimeout` and the margin it adds to it.
const IDLE_MS: f64 = 6_000.0;

/// The refusal of a foreign `Host`, as `rejectDisallowedHost` writes it.
#[derive(Default)]
struct Refusal {
    status: u16,
    body: String,
}

impl HostRefusalResponse for Refusal {
    fn write_head(&mut self, status: u16, _headers: Object) {
        self.status = status;
    }

    fn end(&mut self, body: String) {
        self.body = body;
    }
}

/// The body of a request, not yet read but for what [`RequestBody::invited`] came upon.
pub(super) struct RequestBody {
    first: Option<Result<Frame<Bytes>, hyper::Error>>,
    rest: Incoming,
}

impl RequestBody {
    fn of(rest: Incoming) -> Self {
        Self { first: None, rest }
    }

    /// The body of a client that waits for `100 Continue`, which Node writes before the request
    /// is looked at. hyper writes it once the body is asked for, at the next turn of the
    /// connection.
    async fn invited(rest: Incoming) -> Self {
        let mut out = Self::of(rest);
        let mut asked = false;
        std::future::poll_fn(|cx| {
            if asked {
                return Poll::Ready(());
            }
            asked = true;
            if let Poll::Ready(first) = Pin::new(&mut out.rest).poll_frame(cx) {
                out.first = first;
            }
            cx.waker().wake_by_ref();
            Poll::Pending
        })
        .await;
        out
    }

    async fn frame(&mut self) -> Option<Result<Frame<Bytes>, hyper::Error>> {
        match self.first.take() {
            None => self.rest.frame().await,
            first => first,
        }
    }

    /// The body as text. A body past the limit ends the connection with no answer.
    pub(super) async fn read(mut self) -> Result<String, InternalError> {
        let mut bytes = Vec::new();
        while let Some(frame) = self.frame().await {
            let frame = frame.map_err(|_| InternalError::Thrown)?;
            if let Ok(data) = frame.into_data() {
                if bytes.len() + data.len() > MAX_BODY {
                    return Err(InternalError::BodyTooLarge);
                }
                bytes.extend_from_slice(&data);
            }
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// The connection is to be closed without an answer.
#[derive(Debug, thiserror::Error)]
#[error("Body too large")]
pub(super) struct Destroyed;

/// What `listen` throws.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{0}")]
pub struct ListenError(pub String);

/// The listening server.
pub(super) struct Server {
    closing: AbortController,
    open: Cell<usize>,
    /// Settled once the listener and every connection are gone.
    closed: Task<()>,
    accepting: Cell<bool>,
}

impl Server {
    fn settle_when_idle(&self) {
        if !self.accepting.get() && self.open.get() == 0 && !self.closed.is_settled() {
            self.closed.settle(());
        }
    }
}

impl SetupWizard {
    /// Listens, then waits until the person has saved a configuration.
    pub async fn start(&self) -> Result<(), ListenError> {
        let wizard = self.clone();
        start(async move { wizard.listen().await }).await?;
        let wizard = self.clone();
        start(async move { wizard.wait_for_completion().await }).await;
        Ok(())
    }

    /// Resolves once the server is ready. A wizard that has tried does not try again.
    pub async fn listen(&self) -> Result<(), ListenError> {
        if self.0.server.borrow().is_some() {
            return Ok(());
        }
        let server = Rc::new(Server {
            closing: AbortController::new(),
            open: Cell::new(0),
            closed: Task::pending(),
            accepting: Cell::new(false),
        });
        *self.0.server.borrow_mut() = Some(server.clone());
        let port = self.0.port;
        let listener = tokio::net::TcpListener::bind((SETUP_HOST, port))
            .await
            .map_err(|error| {
                let (code, reason) = match error.kind() {
                    std::io::ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
                    std::io::ErrorKind::AddrNotAvailable => {
                        ("EADDRNOTAVAIL", "address not available")
                    }
                    _ => ("EADDRINUSE", "address already in use"),
                };
                ListenError(format!("listen {code}: {reason} {SETUP_HOST}:{port}"))
            })?;
        server.accepting.set(true);
        let wizard = self.clone();
        drop(start(async move {
            let signal = server.closing.signal();
            loop {
                let Ok(Ok((stream, _))) = abortable(listener.accept(), signal).await else {
                    if signal.aborted() {
                        break;
                    }
                    continue;
                };
                server.open.set(server.open.get() + 1);
                let (wizard, server) = (wizard.clone(), server.clone());
                drop(start(async move {
                    wizard.serve(&server, stream).await;
                    server.open.set(server.open.get() - 1);
                    server.settle_when_idle();
                }));
            }
            drop(listener);
            server.accepting.set(false);
            server.settle_when_idle();
        }));
        (self.0.deps.log)(&format!(
            "Setup wizard running at http://{SETUP_HOST}:{port}"
        ));
        Ok(())
    }

    /// Stops the server. The app calls this once it has started.
    pub async fn shutdown(&self) {
        let Some(server) = self.0.server.borrow().clone() else {
            return;
        };
        server.closing.abort(AbortReason::Aborted);
        if !server.accepting.get() {
            // It never listened, or is already closed.
            server.settle_when_idle();
        }
        server.closed.clone().await;
        let same = self
            .0
            .server
            .borrow()
            .as_ref()
            .is_some_and(|s| Rc::ptr_eq(s, &server));
        if same {
            self.0.server.borrow_mut().take();
        }
    }

    async fn serve(&self, server: &Server, stream: tokio::net::TcpStream) {
        let busy = Rc::new(Cell::new(false));
        // A connection with no next request is closed.
        let idle = AbortController::new();
        let timer = Rc::new(RefCell::new(None::<TimerHandle>));
        let wizard = self.clone();
        let (handling, waiting, expire) = (busy.clone(), timer.clone(), idle.clone());
        let service = service_fn(move |request| {
            let (wizard, busy) = (wizard.clone(), handling.clone());
            let (timer, expire) = (waiting.clone(), expire.clone());
            async move {
                busy.set(true);
                if let Some(pending) = timer.borrow_mut().take() {
                    pending.clear();
                }
                let response = wizard.respond(request).await;
                busy.set(false);
                let armed = set_timeout(IDLE_MS, move || expire.abort(AbortReason::TimedOut));
                armed.unref();
                *timer.borrow_mut() = Some(armed);
                response
            }
        });
        let mut connection = std::pin::pin!(
            http1::Builder::new()
                .title_case_headers(true)
                .max_buf_size(MAX_HEAD)
                .max_headers(MAX_HEADERS)
                .serve_connection(TokioIo::new(stream), service)
        );
        let either = AbortSignal::any(&[server.closing.signal().clone(), idle.signal().clone()]);
        // A connection that is being answered when the server stops is cut; an idle one is
        // closed once what it has been given is written.
        if abortable(connection.as_mut(), &either).await.is_err() && !busy.get() {
            connection.as_mut().graceful_shutdown();
            // A request the browser never finished sending does not hold the server open.
            let limit = AbortController::new();
            let aborter = limit.clone();
            let timer = set_timeout(100.0, move || aborter.abort(AbortReason::TimedOut));
            let _ = abortable(connection.as_mut(), limit.signal()).await;
            timer.clear();
        }
        if let Some(pending) = timer.borrow_mut().take() {
            pending.clear();
        }
    }

    async fn respond(&self, request: Request<Incoming>) -> Result<Response<Chunked>, Destroyed> {
        let kept = request.version() == Version::HTTP_11
            && !request.headers().get_all(CONNECTION).iter().any(|v| {
                let value = latin1(v.as_bytes());
                value
                    .split(',')
                    .any(|token| token.trim().eq_ignore_ascii_case("close"))
            });
        let bad = request.version() == Version::HTTP_11 && !request.headers().contains_key(HOST);
        // Node closes a tunnel nobody listens for.
        if request.method() == Method::CONNECT {
            return Err(Destroyed);
        }
        if !METHODS.contains(&request.method().as_str()) {
            let mut response = bare(StatusCode::BAD_REQUEST);
            let headers = response.headers_mut();
            headers.insert(CONNECTION, HeaderValue::from_static("close"));
            // As hyper refuses what it cannot read itself.
            headers.insert(CONTENT_LENGTH, HeaderValue::from_static("0"));
            return Ok(response);
        }
        let mut response = self.answer(request).await?;
        if kept && !bad {
            keep_alive(&mut response);
        }
        Ok(response)
    }

    async fn answer(&self, request: Request<Incoming>) -> Result<Response<Chunked>, Destroyed> {
        let version = request.version();
        // Node answers an HTTP/1.1 request without a `Host` itself.
        let host = request.headers().get(HOST).map(|v| latin1(v.as_bytes()));
        if host.is_none() && version == Version::HTTP_11 {
            let mut response = bare(StatusCode::BAD_REQUEST);
            response
                .headers_mut()
                .insert(CONNECTION, HeaderValue::from_static("close"));
            return Ok(response);
        }
        let expect = request
            .headers()
            .get(EXPECT)
            .filter(|_| version == Version::HTTP_11)
            .map(|v| expects_continue(&latin1(v.as_bytes())));
        if expect == Some(false) {
            return Ok(bare(StatusCode::EXPECTATION_FAILED));
        }
        let (head, body) = request.into_parts();
        let body = if expect == Some(true) {
            RequestBody::invited(body).await
        } else {
            RequestBody::of(body)
        };
        let options = HostCheckOptions {
            allowed_hosts: self.0.allowed_hosts.clone(),
            trusted_origins: Vec::new(),
        };
        if !is_allowed_host_header(host.as_deref(), &options) {
            let mut refusal = Refusal::default();
            reject_disallowed_host(&mut refusal, Object::new());
            let answer = Answer {
                status: refusal.status,
                headers: vec![("content-type", "application/json")],
                body: refusal.body.into_bytes(),
            };
            return Ok(answer.response());
        }
        let answer = self.handle_request(&head, body).await;
        let answer = match answer {
            Ok(answer) => answer,
            Err(InternalError::BodyTooLarge) => return Err(Destroyed),
            Err(InternalError::Thrown) => {
                let mut out = Object::new();
                out.insert("error", "Internal server error");
                Answer::json(500, &Value::Object(out))
            }
        };
        Ok(answer.response())
    }

    /// Guard for the mutating routes: no hand-off in progress, and the CSRF token.
    fn guard_mutating(&self, token: Option<&str>) -> Result<(), Answer> {
        if self.handoff_in_progress() {
            return Err(self.handoff_refusal(
                "Configuration was already saved. Wait for Strada to finish starting.",
            ));
        }
        self.guard_read(token)
    }

    fn guard_read(&self, token: Option<&str>) -> Result<(), Answer> {
        if token != Some(self.0.csrf_token.as_str()) {
            return Err(Answer::refusal(403, "Invalid CSRF token"));
        }
        Ok(())
    }

    fn handoff_refusal(&self, error: &str) -> Answer {
        let mut out = Object::new();
        out.insert("success", Value::Bool(false));
        out.insert("handoff", Value::Bool(true));
        out.insert("readyUrl", self.0.ready_url.as_str());
        out.insert("error", error);
        Answer::json(409, &Value::Object(out))
    }

    async fn handle_request(
        &self,
        request: &Parts,
        body: RequestBody,
    ) -> Result<Answer, InternalError> {
        let url = request.uri.to_string();
        let method = request.method.clone();
        let tokens: Vec<String> = request
            .headers
            .get_all("x-csrf-token")
            .iter()
            .map(|v| latin1(v.as_bytes()))
            .collect();
        // Node joins the values of a header that comes again.
        let token = (!tokens.is_empty()).then(|| tokens.join(", "));
        let token = token.as_deref();
        let get = method == Method::GET;
        let post = method == Method::POST;

        // `await` of an async method: it starts at once and answers through a promise.
        macro_rules! called {
            ($wizard:ident => $call:expr) => {{
                let $wizard = self.clone();
                start(async move { $call.await }).await
            }};
        }
        macro_rules! guarded {
            ($guard:ident, $handler:expr) => {
                match self.$guard(token) {
                    Ok(()) => $handler,
                    Err(refusal) => Ok(refusal),
                }
            };
        }

        if url.starts_with("/api/setup/browse") && get {
            return guarded!(guard_read, self.handle_browse(&url));
        }
        // The model list drives the providers step: never a 503.
        if (url == "/api/providers/models" || url.starts_with("/api/providers/models?")) && get {
            return called!(wizard => wizard.handle_setup_provider_models());
        }
        if url == "/api/providers/models" && post {
            return called!(wizard => wizard.handle_setup_provider_models_probe(body));
        }
        if url.starts_with("/api/providers/") && get {
            let mut out = Object::new();
            out.insert("error", "Provider API unavailable during setup");
            out.insert("hint", "Use static model list");
            return Ok(Answer::json(503, &Value::Object(out)).uncached());
        }
        if url.starts_with("/api/setup/validate-path") && get {
            return guarded!(guard_read, self.handle_validate_path(&url));
        }
        if url == "/health" && get {
            let mut out = Object::new();
            let status = if self.handoff_in_progress() {
                "starting"
            } else {
                "setup"
            };
            out.insert("status", status);
            out.insert("setupState", self.0.status.borrow().state.as_str());
            return Ok(Answer::json(503, &Value::Object(out)));
        }
        if url == "/api/setup/status" && get {
            return Ok(Answer::json(200, &status_value(&self.0.status.borrow())));
        }
        if url == "/api/setup/csrf" && get {
            if self.handoff_in_progress() {
                return Ok(self.handoff_refusal(
                    "Configuration already saved. Strada is starting the main web app.",
                ));
            }
            let mut out = Object::new();
            out.insert("token", self.0.csrf_token.as_str());
            return Ok(Answer::json(200, &Value::Object(out)).uncached());
        }
        if url == "/api/setup" && post {
            return guarded!(
                guard_mutating,
                called!(wizard => wizard.handle_save_config(body))
            );
        }
        if url == "/api/setup/install-mcp" && post {
            return guarded!(
                guard_mutating,
                called!(wizard => wizard.handle_install_mcp(body))
            );
        }
        if url == "/api/setup/install-dep" && post {
            return guarded!(
                guard_mutating,
                called!(wizard => wizard.handle_install_dep(body))
            );
        }
        if url == "/api/setup/openai/status" && get {
            return guarded!(
                guard_read,
                called!(wizard => wizard.handle_openai_subscription_status())
            );
        }
        // What the current configuration says, so that a re-run does not overwrite a choice.
        if url == "/api/setup/existing" && get {
            return guarded!(guard_read, {
                let place = self.dotenv_place();
                let mut out = Object::new();
                out.insert(
                    "daemonEnabled",
                    read_existing_daemon_setting(&place).map_or(Value::Null, Value::Bool),
                );
                out.insert(
                    "globalDailyBudget",
                    read_existing_budget_setting(&place).map_or(Value::Null, Value::Number),
                );
                Ok(Answer::json(200, &Value::Object(out)))
            });
        }
        if url == "/api/setup/openai/signin" && post {
            return guarded!(
                guard_mutating,
                called!(wizard => wizard.handle_openai_subscription_signin())
            );
        }
        if url == "/api/setup/claude/status" && get {
            return guarded!(guard_read, self.handle_claude_subscription_status());
        }
        if url == "/api/setup/claude/signin" && post {
            return guarded!(
                guard_mutating,
                called!(wizard => wizard.handle_claude_subscription_signin())
            );
        }
        self.fall_back(&method, &url)
    }
}

/// A header value as Node reads it: a byte is a character.
fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}
