//! `fetch`: the request as undici writes it, the redirects, the pool, the abort and the body.

use std::cell::{Cell, RefCell};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Waker};

use rustls_pki_types::CertificateDer;
use sb_js::json::Value;
use sb_js::whatwg_url::parse_url;
use sb_rt::{
    AbortController, AbortReason, AbortSignal, Task, abortable, next_tick, start, yield_now,
};
use sb_security::security::browser_security::{FetchBody, PinnedLookup, TargetResolver};
use tokio::io::{AsyncRead, ReadBuf};
use tokio::time::Instant;

use crate::common::env_proxy::{ProxyTarget, global_dispatcher};
use crate::net::body::{BodyStream, Response};
use crate::net::connect::{self, Conn, Lookup};
use crate::net::decode::Decoder;
use crate::net::fast_timer::set_fast_timeout;
use crate::net::headers::{Headers, byte_string};
use crate::net::http1::{Dialect, Framing, Head, read_head};
use crate::net::socks;
use crate::net::thrown::{ErrorInfo, Thrown};
use crate::net::url::Parts;
use crate::net::warn_if_unchecked;

use crate::net::tls::{self, TlsTrust};

/// The second argument of `fetch`.
#[derive(Clone, Default)]
pub struct RequestInit {
    pub method: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Option<FetchBody>,
    pub signal: Option<AbortSignal>,
    /// `redirect: "manual"`; otherwise redirects are followed.
    pub manual_redirect: bool,
}

fn expects_payload(method: &str) -> bool {
    matches!(
        method,
        "PUT" | "POST" | "PATCH" | "QUERY" | "PROPFIND" | "PROPPATCH"
    )
}

fn invalid_argument(message: &str) -> Thrown {
    Thrown::coded("InvalidArgumentError", message, "UND_ERR_INVALID_ARG")
}

/// `parseInt(value, 10)` of a `content-length` the caller states.
fn stated_length(headers: &Headers) -> Option<f64> {
    let stated = headers.get("content-length")?;
    Some(sb_js::number::parse_int(&stated, 10))
}

fn connection_tokens(value: &str) -> impl Iterator<Item = &str> {
    value.split(',').map(sb_js::trim)
}

/// Whether the connection is not to be used again, which the request says.
fn asks_close(hop: &Hop) -> bool {
    let asked = hop.headers.get("connection").unwrap_or_default();
    hop.method == "HEAD" || connection_tokens(&asked).any(|t| t.eq_ignore_ascii_case("close"))
}

/// What undici's `Request` refuses of the headers, in their order.
fn check_headers(headers: &Headers, node: bool) -> Result<(), Thrown> {
    let token = |t: &str| {
        !t.is_empty()
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c))
    };
    let mut headers = headers.clone();
    // `fetch` writes the host itself.
    headers.remove("host");
    headers.index_names_first();
    for (name, value) in headers.iter() {
        if value.contains(|c: char| c.is_ascii_control() && c != '\t') {
            return Err(invalid_argument(&format!("invalid {name} header")));
        }
        match sb_js::to_lower_case(name).as_str() {
            "content-length" => {
                let digits = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
                let valid = if node {
                    digits
                } else {
                    sb_js::number::parse_int(value, 10).is_finite()
                };
                if !valid {
                    return Err(invalid_argument("invalid content-length header"));
                }
            }
            name @ ("transfer-encoding" | "keep-alive" | "upgrade") => {
                return Err(invalid_argument(&format!("invalid {name} header")));
            }
            "connection" => {
                let valid = if node {
                    connection_tokens(value).all(token)
                } else {
                    matches!(sb_js::to_lower_case(value).as_str(), "close" | "keep-alive")
                };
                if !valid {
                    return Err(invalid_argument("invalid connection header"));
                }
            }
            "expect" => {
                return Err(Thrown::coded(
                    "NotSupportedError",
                    "expect header not supported",
                    "UND_ERR_NOT_SUPPORTED",
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// How the body goes out.
#[derive(Clone, Copy, PartialEq)]
enum Sending {
    /// Under this length, or under none for a method that then says none.
    Length(Option<f64>),
    /// Zero was stated for a method that carries no payload: undici takes that for unknown.
    Chunked,
}

impl Hop {
    fn sending(&self) -> (Sending, f64) {
        let length = self.body.as_deref().map_or(0, <[u8]>::len) as f64;
        if length == 0.0 {
            // A method that carries a payload says its length even when there is none.
            let said = expects_payload(&self.method).then_some(0.0);
            return (Sending::Length(said), length);
        }
        let stated = stated_length(&self.headers).unwrap_or(length);
        if stated == 0.0 && !expects_payload(&self.method) {
            return (Sending::Chunked, length);
        }
        (Sending::Length(Some(stated)), length)
    }

    /// More body than was stated: undici's body iterator then never settles, and nothing is sent.
    fn stalls(&self) -> bool {
        matches!(self.sending(), (Sending::Length(Some(stated)), length) if stated < length)
    }

    /// Less body than was stated is refused once it has been written.
    fn falls_short(&self) -> bool {
        let Some(stated) = self
            .body
            .as_ref()
            .and_then(|_| stated_length(&self.headers))
        else {
            return false;
        };
        let unstated = stated == 0.0 && !expects_payload(&self.method);
        let length = self.body.as_deref().map_or(0, <[u8]>::len) as f64;
        !unstated && stated != length
    }
}

/// `Math.random()`.
fn math_random() -> f64 {
    let mut bytes = [0; 8];
    // Where the system has no randomness left the jitter is none.
    if getrandom::fill(&mut bytes).is_err() {
        return 0.0;
    }
    (u64::from_le_bytes(bytes) >> 11) as f64 / (1_u64 << 53) as f64
}

/// What the original takes from its globals: `fetch` and `Math.random`.
pub trait Fetch {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>>;

    fn random(&self) -> f64 {
        math_random()
    }
}

const CONNECT_TIMEOUT_MS: f64 = 10_000.0;
const TLS_RECORD: usize = 16_384;
const HEADERS_TIMEOUT_MS: f64 = 300_000.0;
const BODY_TIMEOUT_MS: f64 = 300_000.0;
const KEEP_ALIVE_MS: f64 = 4_000.0;
const MAX_REDIRECTS: u32 = 20;

fn headers_timeout() -> Thrown {
    Thrown::coded(
        "HeadersTimeoutError",
        "Headers Timeout Error",
        "UND_ERR_HEADERS_TIMEOUT",
    )
}

/// How long the pinned client's unused connection waits for a request: its undici sets no limit.
const SPARE_KEEP_MS: f64 = 600_000.0;

/// The ports `fetch` refuses.
const BAD_PORTS: &[u16] = &[
    1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102,
    103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427, 465,
    512, 513, 514, 515, 526, 530, 531, 532, 540, 548, 554, 556, 563, 587, 601, 636, 989, 990, 993,
    995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668,
    6669, 6679, 6697, 10080,
];

/// Why a request or a body was stopped.
#[derive(Clone)]
struct Stop {
    controller: AbortController,
    why: Rc<RefCell<Option<Thrown>>>,
}

impl Stop {
    fn new() -> Self {
        Self {
            controller: AbortController::new(),
            why: Rc::default(),
        }
    }

    fn raise(&self, why: Thrown) {
        if !self.controller.signal().aborted() {
            *self.why.borrow_mut() = Some(why);
            self.controller.abort(AbortReason::Aborted);
        }
    }

    fn why(&self) -> Option<Thrown> {
        self.why.borrow().clone()
    }

    /// Why it was stopped, once it is.
    async fn stopped(&self) -> Thrown {
        let _ = abortable(std::future::pending::<()>(), self.controller.signal()).await;
        self.why().unwrap_or_else(Thrown::abort_error)
    }

    /// The work, ended by the signal or by `timeout`.
    async fn run<T>(
        &self,
        timeout: f64,
        late: impl FnOnce() -> Thrown + 'static,
        work: impl Future<Output = Result<T, Thrown>>,
    ) -> Result<T, Thrown> {
        let timer = {
            let stop = self.clone();
            set_fast_timeout(timeout, move || stop.raise(late()))
        };
        let done = abortable(work, self.controller.signal()).await;
        drop(timer);
        match done {
            Ok(done) => done,
            Err(_) => Err(self.why().unwrap_or_else(Thrown::abort_error)),
        }
    }
}

/// Follows the caller's signal with `stop`, until dropped.
struct Following(Option<(AbortSignal, Vec<u64>)>);

impl Following {
    fn new(signal: Option<&AbortSignal>, stop: &Stop) -> Self {
        Self(signal.map(|signal| {
            if let Some(reason) = signal.reason() {
                stop.raise(Thrown::from_reason(&reason));
            }
            let stop = stop.clone();
            let id = signal.add_listener(move |reason| {
                stop.raise(Thrown::from_reason(reason));
                Ok(())
            });
            (signal.clone(), vec![id])
        }))
    }

    /// What else the caller's abort does, after it has stopped the request.
    fn then(&mut self, also: impl FnOnce() + 'static) {
        if let Some((signal, ids)) = &mut self.0 {
            ids.push(signal.add_listener(move |_| {
                also();
                Ok(())
            }));
        }
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        if let Some((signal, ids)) = &self.0 {
            for id in ids {
                signal.remove_listener(*id);
            }
        }
    }
}

struct Idle {
    key: String,
    conn: Conn,
    until: Instant,
}

impl Idle {
    fn new(key: String, conn: Conn, keep: f64) -> Self {
        let keep = std::time::Duration::from_millis(keep as u64);
        Self {
            key,
            conn,
            until: Instant::now() + keep,
        }
    }
}

enum Kind {
    /// The global dispatcher, which the environment's proxy replaces.
    Global(Lookup),
    /// An `Agent` whose lookup answers only the vetted addresses.
    Pinned(PinnedLookup),
    /// An `Agent` of its own, trusting these certificates alone: no proxy.
    Agent(Vec<CertificateDer<'static>>),
}

struct Inner {
    kind: Kind,
    trust: TlsTrust,
    tls: RefCell<Option<std::sync::Arc<rustls::ClientConfig>>>,
    pool: RefCell<Vec<Idle>>,
    /// Requests and bodies under way, for `close` and `destroy`.
    active: RefCell<Vec<(u64, Stop)>>,
    next: Cell<u64>,
    drained: RefCell<Vec<Task<()>>>,
    closed: Cell<bool>,
    destroyed: Cell<bool>,
}

/// One dispatcher and its connections. Clones are the same one.
#[derive(Clone)]
pub struct Client(Rc<Inner>);

/// One of the requests under way; dropping it takes it off the list.
struct Active {
    client: Client,
    id: u64,
}

impl Drop for Active {
    fn drop(&mut self) {
        let inner = &self.client.0;
        inner.active.borrow_mut().retain(|(id, _)| *id != self.id);
        if inner.active.borrow().is_empty() {
            for waiting in inner.drained.take() {
                waiting.settle(());
            }
        }
    }
}

fn fetch_failed(cause: Thrown) -> Thrown {
    Thrown::caused("fetch failed", cause)
}

/// undici's error for a proxy it could not use, over what went wrong.
fn through_proxy(name: &str, message: &str, code: &str, cause: Thrown) -> Thrown {
    Thrown::from(ErrorInfo {
        name: name.to_owned(),
        message: message.into(),
        code: Some(Value::from(code)),
        cause: Some(cause),
        ..ErrorInfo::default()
    })
}

fn assertion(expression: &str) -> Thrown {
    Thrown::coded(
        "AssertionError",
        format!("The expression evaluated to a falsy value:\n\n  assert({expression})\n"),
        "ERR_ASSERTION",
    )
}

fn invalid_url() -> Thrown {
    Thrown::from(ErrorInfo {
        name: "TypeError".to_owned(),
        message: "Invalid URL".into(),
        code: Some(Value::from("ERR_INVALID_URL")),
        ..ErrorInfo::default()
    })
}

/// `new Request`: the method, normalised.
fn method_of(method: Option<&str>) -> Result<String, Thrown> {
    let Some(method) = method else {
        return Ok("GET".to_owned());
    };
    let token = |c: char| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c);
    if method.is_empty() || !method.chars().all(token) {
        return Err(Thrown::type_error(format!(
            "'{method}' is not a valid HTTP method."
        )));
    }
    let upper = method.to_ascii_uppercase();
    if matches!(upper.as_str(), "CONNECT" | "TRACE" | "TRACK") {
        return Err(Thrown::type_error(format!(
            "'{method}' HTTP method is unsupported."
        )));
    }
    let known = ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"];
    Ok(if known.contains(&upper.as_str()) {
        upper
    } else {
        method.to_owned()
    })
}

/// Whether the address is one a browser would trust without TLS.
fn trustworthy(url: &Parts) -> bool {
    let host = url.socket_host();
    url.scheme == "https"
        || host == "localhost"
        || host.ends_with(".localhost")
        || host == "::1"
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

struct Hop {
    url: Parts,
    method: String,
    headers: Headers,
    body: Option<Rc<[u8]>>,
    /// Sent by `undici.request`, which adds no header of its own.
    plain: bool,
    /// A string body brings its `content-type`.
    text_body: bool,
}

impl Client {
    fn new(kind: Kind, trust: TlsTrust) -> Self {
        Self(Rc::new(Inner {
            kind,
            trust,
            tls: RefCell::default(),
            pool: RefCell::default(),
            active: RefCell::default(),
            next: Cell::new(0),
            drained: RefCell::default(),
            closed: Cell::new(false),
            destroyed: Cell::new(false),
        }))
    }

    /// Node's `fetch`.
    pub fn global() -> Self {
        Self::global_with(TlsTrust::default(), None)
    }

    /// Node's `fetch` with more roots, or a resolver in place of the system's.
    pub fn global_with(trust: TlsTrust, resolver: Option<TargetResolver>) -> Self {
        let lookup = resolver.map_or(Lookup::System, Lookup::Injected);
        Self::new(Kind::Global(lookup), trust)
    }

    pub(crate) fn pinned(lookup: PinnedLookup, trust: TlsTrust) -> Self {
        Self::new(Kind::Pinned(lookup), trust)
    }

    /// `new Agent({ connect: { ca } })`: trusts the certificates of `pem` alone.
    pub fn agent_with_ca(pem: &[u8]) -> Self {
        Self::new(Kind::Agent(tls::pem_certificates(pem)), TlsTrust::default())
    }

    /// `agent.close()` of [`Client::agent_with_ca`].
    pub fn close_agent(&self) -> Task<()> {
        self.close()
    }

    /// `agent.close()`: done when nothing is under way.
    pub(crate) fn close(&self) -> Task<()> {
        self.0.closed.set(true);
        self.0.pool.borrow_mut().clear();
        let done = Task::pending();
        if self.0.active.borrow().is_empty() {
            done.settle(());
        } else {
            self.0.drained.borrow_mut().push(done.clone());
        }
        done
    }

    /// `agent.destroy()`.
    pub(crate) fn destroy(&self) {
        self.0.destroyed.set(true);
        self.0.pool.borrow_mut().clear();
        let active: Vec<Stop> = self
            .0
            .active
            .borrow()
            .iter()
            .map(|(_, s)| s.clone())
            .collect();
        for stop in active {
            stop.raise(Thrown::coded(
                "ClientDestroyedError",
                "The client is destroyed",
                "UND_ERR_DESTROYED",
            ));
        }
    }

    fn tls_config(&self) -> Result<std::sync::Arc<rustls::ClientConfig>, Thrown> {
        if let Some(config) = self.0.tls.borrow().as_ref() {
            return Ok(config.clone());
        }
        let config = match &self.0.kind {
            Kind::Agent(ca) => tls::own_roots_config(ca)?,
            _ => self.0.trust.config()?,
        };
        *self.0.tls.borrow_mut() = Some(config.clone());
        Ok(config)
    }

    fn track(&self, stop: &Stop) -> Active {
        let id = self.0.next.get();
        self.0.next.set(id + 1);
        self.0.active.borrow_mut().push((id, stop.clone()));
        Active {
            client: self.clone(),
            id,
        }
    }

    fn proxy_for(&self, url: &Parts) -> Option<ProxyTarget> {
        match &self.0.kind {
            Kind::Global(_) => global_dispatcher()?.proxy_for(url).cloned(),
            Kind::Pinned(_) | Kind::Agent(_) => None,
        }
    }

    fn lookup(&self) -> Lookup {
        match &self.0.kind {
            Kind::Global(lookup) => lookup.clone(),
            Kind::Pinned(pinned) => Lookup::Pinned(pinned.clone()),
            Kind::Agent(_) => Lookup::System,
        }
    }

    /// The pinned client's undici connects anew at once when it has destroyed a connection
    /// itself, sends nothing on the new one and gives it to the next request. Node's does not.
    fn spare(&self, url: &Parts) {
        let inner = &self.0;
        if matches!(inner.kind, Kind::Global(_)) || inner.closed.get() || inner.destroyed.get() {
            return;
        }
        let (client, url) = (self.clone(), url.clone());
        start(async move {
            if let Ok(conn) = client.open(&url, None).await
                && !client.0.closed.get()
                && !client.0.destroyed.get()
            {
                let key = format!("{} ", url.origin());
                let idle = Idle::new(key, conn, SPARE_KEEP_MS);
                client.0.pool.borrow_mut().push(idle);
            }
        });
    }

    fn idle(&self, key: &str) -> Option<Conn> {
        loop {
            let at = self.0.pool.borrow().iter().position(|i| i.key == key)?;
            let mut idle = self.0.pool.borrow_mut().remove(at);
            if Instant::now() >= idle.until {
                continue;
            }
            // A server that closed, or sent what nobody asked for, is readable now.
            let mut probe = [0; 1];
            let mut buffer = ReadBuf::new(&mut probe);
            let mut context = Context::from_waker(Waker::noop());
            if Pin::new(&mut idle.conn.io)
                .poll_read(&mut context, &mut buffer)
                .is_pending()
            {
                return Some(idle.conn);
            }
        }
    }

    /// A new connection for this URL.
    async fn open(&self, url: &Parts, proxy: Option<&ProxyTarget>) -> Result<Conn, Thrown> {
        let secure = url.scheme == "https";
        let host = url.socket_host();
        let port = url.port_or_default();
        let lookup = self.lookup();
        if secure || proxy.is_some_and(|proxy| proxy.url.scheme == "https") {
            warn_if_unchecked();
        }
        let Some(proxy) = proxy else {
            let addresses = lookup.addresses(host).await?;
            let conn = connect::tcp(&addresses, port).await?;
            return if secure {
                connect::tls(conn, host, self.tls_config()?).await
            } else {
                Ok(conn)
            };
        };
        let through = &proxy.url;
        let addresses = lookup.addresses(through.socket_host()).await?;
        let mut conn = connect::tcp(&addresses, through.port_or_default()).await?;
        if through.scheme.starts_with("socks") {
            let (user, password) = through
                .credentials()
                .map_err(|()| Thrown::named("URIError", "URI malformed"))?;
            socks::handshake(&mut conn, host, port, &user, &password).await?;
        } else {
            if through.scheme == "https" {
                conn = connect::tls(conn, through.socket_host(), self.tls_config()?)
                    .await
                    .map_err(|error| {
                        if error.code().as_deref() == Some("ERR_TLS_CERT_ALTNAME_INVALID") {
                            through_proxy(
                                "SecureProxyConnectionError",
                                "Secure Proxy Connection failed",
                                "UND_ERR_PRX_TLS",
                                error,
                            )
                        } else {
                            error
                        }
                    })?;
            }
            if !secure {
                return Ok(conn);
            }
            let mut request = format!(
                "CONNECT {}:{port} HTTP/1.1\r\nhost: {}\r\nconnection: close\r\n",
                url.hostname, url.host
            );
            if let Some(authorization) = &proxy.authorization {
                request.push_str(&format!("proxy-authorization: {authorization}\r\n"));
            }
            request.push_str("proxy-connection: keep-alive\r\n\r\n");
            let status = connect::connect_request(&mut conn, request.as_bytes(), Dialect::Undici8)
                .await
                .map_err(|error| {
                    if error.code().as_deref() == Some("UND_ERR_SOCKET") {
                        through_proxy(
                            "ProxyConnectionError",
                            "Proxy Connection failed",
                            "UND_ERR_PRX_CONN",
                            error,
                        )
                    } else {
                        error
                    }
                })?;
            if status != 200.0 {
                let aborted = Thrown::coded(
                    "AbortError",
                    format!(
                        "Proxy response ({}) !== 200 when HTTP Tunneling",
                        sb_js::number::number_to_string(status)
                    ),
                    "UND_ERR_ABORTED",
                );
                return Err(Thrown::from(ErrorInfo {
                    name: "Error".to_owned(),
                    message: "Request was cancelled.".into(),
                    code: Some(Value::Number(0.0)),
                    cause: Some(aborted),
                    dom: true,
                    ..ErrorInfo::default()
                }));
            }
        }
        if secure {
            connect::tls(conn, host, self.tls_config()?).await
        } else {
            Ok(conn)
        }
    }

    /// The bytes of the request: an HTTP proxy that only forwards gets the whole URL.
    fn request_bytes(&self, hop: &Hop, proxy: Option<&ProxyTarget>) -> Vec<u8> {
        let url = &hop.url;
        let forwarding =
            proxy.filter(|p| url.scheme == "http" && !p.url.scheme.starts_with("socks"));
        let node = matches!(self.0.kind, Kind::Global(_));

        // What fetch itself adds, in its order.
        let mut headers = hop.headers.clone();
        headers.remove("host");
        headers.remove("content-length");
        headers.remove("connection");
        let add = |headers: &mut Headers, name: &str, value: &str| {
            if !headers.has(name) {
                headers.push(name, value);
            }
        };
        if hop.plain {
            return self.framed(hop, headers, forwarding);
        }
        if hop.text_body {
            add(&mut headers, "content-type", "text/plain;charset=UTF-8");
        }
        add(&mut headers, "accept", "*/*");
        add(&mut headers, "accept-language", "*");
        // npm undici 6 sends it to any URL; Node's only to a potentially trustworthy one.
        if !node || trustworthy(url) {
            headers.set("sec-fetch-mode", "cors");
        }
        add(
            &mut headers,
            "user-agent",
            if node { "node" } else { "undici" },
        );
        // A conditional request is one that is not to be answered from a cache.
        let conditional = [
            "if-modified-since",
            "if-none-match",
            "if-unmodified-since",
            "if-match",
            "if-range",
        ];
        if conditional.iter().any(|name| headers.has(name)) {
            add(&mut headers, "pragma", "no-cache");
            add(&mut headers, "cache-control", "no-cache");
        }
        if headers.has("range") {
            headers.append("accept-encoding", "identity");
        }
        let encodings = match (url.scheme.as_str(), node) {
            ("https", true) => "br, gzip, deflate, zstd",
            ("https", false) => "br, gzip, deflate",
            _ => "gzip, deflate",
        };
        add(&mut headers, "accept-encoding", encodings);
        self.framed(hop, headers, forwarding)
    }

    /// The request with these headers, in the bytes that go out.
    fn framed(&self, hop: &Hop, mut headers: Headers, forwarding: Option<&ProxyTarget>) -> Vec<u8> {
        let url = &hop.url;
        let node = matches!(self.0.kind, Kind::Global(_));
        let connection = if asks_close(hop) {
            "close"
        } else {
            "keep-alive"
        };

        let mut target = url.target();
        // A `?` with nothing after it is still sent.
        let before_fragment = url.href.strip_suffix(url.fragment.as_str());
        if node && url.query.is_empty() && before_fragment.is_some_and(|h| h.ends_with('?')) {
            target.push('?');
        }
        if forwarding.is_some() {
            target.insert_str(0, &url.origin());
        }
        headers.index_names_first();
        if !node {
            // Set on a plain object, this one is its prototype.
            headers.remove_exactly("__proto__");
        }
        let mut text = format!(
            "{} {target} HTTP/1.1\r\nhost: {}\r\nconnection: {connection}\r\n",
            hop.method, url.host
        );
        if let Some(authorization) = forwarding.and_then(|p| p.authorization.as_ref()) {
            text.push_str(&format!("proxy-authorization: {authorization}\r\n"));
        }
        for (name, value) in headers.iter() {
            text.push_str(&format!("{name}: {value}\r\n"));
        }
        let (sending, length) = hop.sending();
        match sending {
            Sending::Length(None) => {}
            Sending::Length(Some(length)) => {
                let length = sb_js::number::number_to_string(length);
                text.push_str(&format!("content-length: {length}\r\n"));
            }
            Sending::Chunked => {
                text.push_str(&format!(
                    "transfer-encoding: chunked\r\n\r\n{:x}",
                    length as u64
                ));
            }
        }
        text.push_str("\r\n");
        // Header values are Latin-1, one byte a character.
        let mut bytes: Vec<u8> = text.chars().map(|c| c as u8).collect();
        bytes.extend_from_slice(hop.body.as_deref().unwrap_or_default());
        if sending == Sending::Chunked {
            bytes.extend_from_slice(b"\r\n0\r\n\r\n");
        }
        bytes
    }

    /// Writes the request on a pooled or a new connection and reads the head of the answer.
    async fn exchange(&self, hop: &Hop, stop: &Stop) -> Result<(Head, Conn, String), Thrown> {
        if self.0.destroyed.get() {
            return Err(Thrown::coded(
                "ClientDestroyedError",
                "The client is destroyed",
                "UND_ERR_DESTROYED",
            ));
        }
        if self.0.closed.get() {
            return Err(Thrown::coded(
                "ClientClosedError",
                "The client is closed",
                "UND_ERR_CLOSED",
            ));
        }
        let url = &hop.url;
        let node = matches!(self.0.kind, Kind::Global(_));
        if node && global_dispatcher().is_some_and(|d| d.unusable) {
            return Err(invalid_argument("Invalid URL"));
        }
        let proxy = self.proxy_for(url);
        if proxy.is_some() && hop.headers.has("proxy-authorization") {
            return Err(invalid_argument(
                "Proxy-Authorization should be sent in ProxyAgent constructor",
            ));
        }
        check_headers(&hop.headers, node)?;
        let through = proxy
            .as_ref()
            .map(|p| p.url.href.as_str())
            .unwrap_or_default();
        let key = format!("{} {through}", url.origin());

        let idle = self.idle(&key);
        let fresh = idle.is_none();
        let mut conn = match idle {
            Some(conn) => conn,
            None => {
                let at = format!("{}:{}", url.hostname, url.port_or_default());
                let late = move || {
                    Thrown::coded(
                        "ConnectTimeoutError",
                        format!(
                            "Connect Timeout Error (attempted address: {at}, timeout: 10000ms)"
                        ),
                        "UND_ERR_CONNECT_TIMEOUT",
                    )
                };
                stop.run(CONNECT_TIMEOUT_MS, late, self.open(url, proxy.as_ref()))
                    .await?
            }
        };

        if hop.stalls() {
            let why = stop.stopped().await;
            self.spare(url);
            return Err(why);
        }
        let bytes = self.request_bytes(hop, proxy.as_ref());
        let answered = async {
            // A server may answer and close before it has read everything.
            let short = hop.falls_short();
            // The socket is destroyed at once: what a new TLS connection has not sent by then,
            // less than one record, is lost.
            let lost = short && fresh && url.scheme == "https" && bytes.len() < TLS_RECORD;
            let written = if lost {
                Ok(())
            } else {
                conn.write(&bytes).await
            };
            if short {
                return Err(Thrown::coded(
                    "RequestContentLengthMismatchError",
                    "Request body length does not match content-length header",
                    "UND_ERR_REQ_CONTENT_LENGTH_MISMATCH",
                ));
            }
            let dialect = if node {
                Dialect::Undici8
            } else {
                Dialect::Undici6
            };
            let head = loop {
                let head = match read_head(&mut conn, dialect).await {
                    Ok(head) => head,
                    Err(error) => return Err(written.err().unwrap_or(error)),
                };
                if head.status == 100.0 {
                    return Err(connect::bad_response());
                }
                // Nothing asked for another protocol.
                if head.status == 101.0 && (node || head.upgrade) {
                    return Err(if head.upgrade {
                        Thrown::coded("SocketError", "bad upgrade", "UND_ERR_SOCKET")
                    } else {
                        assertion("upgrade")
                    });
                }
                if head.status < 100.0 {
                    return Err(assertion("statusCode >= 100"));
                }
                if head.status >= 200.0 {
                    break head;
                }
            };
            Ok((head, conn))
        };
        let (head, conn) = stop
            .run(HEADERS_TIMEOUT_MS, headers_timeout, answered)
            .await
            .inspect_err(|_| {
                // Given up by this side: stopped, or refused as too short.
                if stop.why().is_some() || hop.falls_short() {
                    self.spare(url);
                }
            })?;
        if head.status == 407.0 && proxy.is_some() && url.scheme == "http" {
            return Err(Thrown::coded(
                "InvalidArgumentError",
                "Proxy Authentication Required (407)",
                "UND_ERR_INVALID_ARG",
            ));
        }
        Ok((head, conn, key))
    }

    /// npm undici's `request` over the dispatcher `fetch` uses: one request with the headers given
    /// and no others, its answer as it came, and an error as it was thrown.
    pub async fn request(&self, url: &str, init: RequestInit) -> Result<Response, Thrown> {
        let url = Parts::of(&parse_url(url, None).ok_or_else(invalid_url)?);
        let method = method_of(init.method.as_deref())?;
        let headers = Headers::from_init(&init.headers)?;
        let body = init.body.map(|body| match body {
            FetchBody::Bytes(bytes) => bytes,
            FetchBody::Text(text) => Rc::from(text.into_bytes()),
        });
        if let Some(reason) = init.signal.as_ref().and_then(AbortSignal::reason) {
            return Err(Thrown::from_reason(&reason));
        }
        let stop = Stop::new();
        let following = Following::new(init.signal.as_ref(), &stop);
        let active = self.track(&stop);
        let hop = Hop {
            url,
            method,
            headers,
            body,
            plain: true,
            text_body: false,
        };
        let (head, conn, key) = self.exchange(&hop, &stop).await.map_err(|error| {
            // `fetch` alone words a tunnel that was refused as a request that was cancelled.
            match error.cause() {
                Some(refused) if refused.code().as_deref() == Some("UND_ERR_ABORTED") => {
                    refused.clone()
                }
                _ => error,
            }
        })?;
        let answer = Answer {
            keep: self.keep(&head, &hop),
            head,
            conn,
            key,
            decoder: Decoder::none(),
        };
        Ok(self.respond(answer, &hop, false, false, stop, following, active))
    }

    async fn run(self, input: String, init: RequestInit) -> Result<Response, Thrown> {
        byte_string(init.method.as_deref().unwrap_or_default())?;
        for (name, value) in &init.headers {
            byte_string(name)?;
            byte_string(value)?;
        }
        let Some(parsed) = parse_url(&input, None) else {
            let mut error = ErrorInfo {
                name: "TypeError".to_owned(),
                message: format!("Failed to parse URL from {input}").into(),
                ..ErrorInfo::default()
            };
            error.cause = Some(invalid_url());
            return Err(Thrown::from(error));
        };
        let url = Parts::of(&parsed);
        if !url.username.is_empty() || !url.password.is_empty() {
            return Err(Thrown::type_error(format!(
                "Request cannot be constructed from a URL that includes credentials: {input}"
            )));
        }
        let method = method_of(init.method.as_deref())?;
        let headers = Headers::from_init(&init.headers)?;
        if init.body.is_some() && (method == "GET" || method == "HEAD") {
            return Err(Thrown::type_error(
                "Request with GET/HEAD method cannot have body.",
            ));
        }
        let text_body = matches!(init.body, Some(FetchBody::Text(_)));
        let body: Option<Rc<[u8]>> = init.body.map(|body| match body {
            FetchBody::Bytes(bytes) => bytes,
            FetchBody::Text(text) => Rc::from(text.into_bytes()),
        });
        if let Some(reason) = init.signal.as_ref().and_then(AbortSignal::reason) {
            return Err(Thrown::from_reason(&reason));
        }

        let stop = Stop::new();
        let following = Following::new(init.signal.as_ref(), &stop);
        let active = self.track(&stop);
        let mut hop = Hop {
            url,
            method,
            headers,
            body,
            plain: false,
            text_body,
        };
        let mut redirects = 0;
        let mut misdirected = false;
        let mut spare: Option<Idle> = None;
        loop {
            if !matches!(hop.url.scheme.as_str(), "http" | "https") {
                let said = match hop.url.scheme.as_str() {
                    "about" => "about scheme is not supported",
                    "file" => "not implemented... yet...",
                    _ => "unknown scheme",
                };
                return Err(fetch_failed(Thrown::error(said)));
            }
            if BAD_PORTS.contains(&hop.url.port_or_default()) {
                return Err(fetch_failed(Thrown::error("bad port")));
            }
            let (head, conn, key) = match self.exchange(&hop, &stop).await {
                Ok(answered) => answered,
                Err(error) => {
                    // An abort is the caller's own reason, not a failure of the network.
                    let aborted = init.signal.as_ref().is_some_and(AbortSignal::aborted);
                    return Err(if aborted { error } else { fetch_failed(error) });
                }
            };
            let redirect =
                !init.manual_redirect && matches!(head.status as u16, 301 | 302 | 303 | 307 | 308);
            let location = head.headers.get("location");
            let follows = redirect && location.as_ref().is_some_and(|l| !l.is_empty());
            let decoder = if follows {
                Decoder::none()
            } else {
                self.decoder(&head, &hop).map_err(fetch_failed)?
            };
            if head.status == 407.0 {
                return Err(fetch_failed(Thrown::error("")));
            }
            // A misdirected request is sent once more.
            let again = head.status == 421.0 && !std::mem::replace(&mut misdirected, true);
            if !again && (!redirect || location.is_none()) {
                // A redirect to nowhere has its connection cut all the same.
                let cut = redirect && matches!(self.0.kind, Kind::Global(_));
                let answer = Answer {
                    keep: self.keep(&head, &hop),
                    head,
                    conn,
                    key,
                    decoder,
                };
                return Ok(self.respond(answer, &hop, redirects > 0, cut, stop, following, active));
            }
            let next = location
                .filter(|_| !again)
                .map(|location| redirected_to(&location, &hop.url, redirects))
                .transpose()
                .map_err(fetch_failed)?;
            // The connection goes back once the next request has one, so a chain of redirects
            // alternates between two, as undici's does.
            if let Some(idle) = spare.take() {
                self.0.pool.borrow_mut().push(idle);
            }
            let status = head.status;
            spare = self.reusable(&head, conn, key, &hop);
            let Some(next) = next else { continue };
            misdirected = false;
            redirects += 1;
            if (status == 303.0 && hop.method != "GET" && hop.method != "HEAD")
                || ((status == 301.0 || status == 302.0) && hop.method == "POST")
            {
                hop.method = "GET".to_owned();
                hop.body = None;
                hop.text_body = false;
                for name in [
                    "content-encoding",
                    "content-language",
                    "content-location",
                    "content-type",
                    "content-length",
                ] {
                    hop.headers.remove(name);
                }
            }
            if next.origin() != hop.url.origin() {
                for name in ["authorization", "proxy-authorization", "cookie", "host"] {
                    hop.headers.remove(name);
                }
            }
            hop.url = next;
        }
    }

    /// The codings of a response's body, which are refused before anything else of it is.
    fn decoder(&self, head: &Head, hop: &Hop) -> Result<Decoder, Thrown> {
        let node = matches!(self.0.kind, Kind::Global(_));
        match head.headers.get("content-encoding") {
            Some(coding) if !null_body(head, hop) => Decoder::new(&coding, node),
            _ => Ok(Decoder::none()),
        }
    }

    /// For how many milliseconds the connection may be used again, if at all.
    fn keep(&self, head: &Head, hop: &Hop) -> Option<f64> {
        // A request that asked to close, or sent a body its method does not carry.
        let sent = hop.body.as_ref().is_some_and(|body| !body.is_empty());
        if !head.keep_alive || asks_close(hop) || (sent && !expects_payload(&hop.method)) {
            return None;
        }
        let said = head.headers.get("keep-alive").unwrap_or_default();
        let hint = if matches!(self.0.kind, Kind::Global(_)) {
            said.split(',').find_map(|part| {
                let part = part.trim_start_matches([' ', '\t']);
                let (name, seconds) = part.split_at_checked("timeout=".chars().count())?;
                (name.eq_ignore_ascii_case("timeout=")).then(|| leading_digits(seconds))?
            })
        } else {
            said.split("timeout=").skip(1).find_map(leading_digits)
        };
        // undici takes two seconds off a hint.
        let keep = hint.map_or(KEEP_ALIVE_MS, |s| (s * 1000.0 - 2000.0).min(600_000.0));
        (keep > 0.0).then_some(keep)
    }

    /// The connection of an answer nobody reads, whose whole body has already arrived.
    fn reusable(&self, head: &Head, mut conn: Conn, key: String, hop: &Hop) -> Option<Idle> {
        let keep = self.keep(head, hop)?;
        let rest = Framing::of(head, &hop.method).arrived(&conn)?;
        conn.buffer.clear();
        rest.is_empty().then(|| Idle::new(key, conn, keep))
    }

    /// `cut` ends the connection here, so a body still under way fails.
    #[allow(clippy::too_many_arguments)]
    fn respond(
        &self,
        answer: Answer,
        hop: &Hop,
        redirected: bool,
        cut: bool,
        stop: Stop,
        following: Following,
        active: Active,
    ) -> Response {
        let Answer {
            head,
            mut conn,
            key,
            decoder,
            keep,
        } = answer;
        // undici takes a reset for the end where the answer is its connection's last.
        conn.reset_ends = !head.keep_alive;
        let framing = Framing::of(&head, &hop.method);
        if cut && framing.arrived(&conn).is_none() {
            let aborted = Thrown::dom("AbortError", "The operation was aborted.", 20.0);
            stop.raise(Thrown::caused("terminated", aborted));
        }
        let no_body = null_body(&head, hop);
        let reading = Reading {
            client: self.clone(),
            state: RefCell::new(Some(State {
                conn,
                framing,
                decoder,
                pool: keep.map(|keep| (key, keep)),
                _active: active,
            })),
            stop,
            url: hop.url.clone(),
            plain: hop.plain,
            over: Cell::new(false),
            following: RefCell::new(Some(following)),
            last: RefCell::default(),
            cancelled: Cell::new(false),
        };
        reading.finish_if_done();
        let reading = Rc::new(reading);
        let abandoned = Rc::downgrade(&reading);
        if let Some(following) = reading.following.borrow_mut().as_mut() {
            following.then(move || {
                if let Some(reading) = abandoned.upgrade() {
                    reading.abandon();
                }
            });
        }
        let body: Option<Rc<dyn BodyStream>> = (!no_body).then(|| {
            let body: Rc<dyn BodyStream> = Rc::new(NetBody(reading));
            body
        });
        let mut response = Response::new(head.status, head.headers, body);
        response.status_text = head.reason;
        response.url = hop
            .url
            .href
            .split('#')
            .next()
            .unwrap_or_default()
            .to_owned();
        response.redirected = redirected;
        response
    }
}

/// A response whose head has been read.
struct Answer {
    head: Head,
    conn: Conn,
    key: String,
    decoder: Decoder,
    keep: Option<f64>,
}

fn null_body(head: &Head, hop: &Hop) -> bool {
    hop.method == "HEAD" || matches!(head.status as u16, 101 | 204 | 205 | 304)
}

/// `(\d+)` at the start of the text.
fn leading_digits(text: &str) -> Option<f64> {
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    (!digits.is_empty()).then(|| sb_js::number::parse_int(&digits, 10))
}

/// Where a redirect leads, by undici's rules and in their order.
fn redirected_to(location: &str, from: &Parts, redirects: u32) -> Result<Parts, Thrown> {
    let blank = [' ', '\t'];
    if location.starts_with(blank) || location.ends_with(blank) {
        // No header value to undici, which leaves it a string.
        return Err(Thrown::type_error(format!(
            "Cannot create property 'hash' on string '{location}'"
        )));
    }
    let plain = location.chars().all(|c| (' '..='~').contains(&c));
    let location = if plain {
        location.to_owned()
    } else {
        // The header's bytes are read as UTF-8.
        let bytes: Vec<u8> = location.chars().map(|c| c as u8).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let next = parse_url(&location, Some(&from.href)).ok_or_else(invalid_url)?;
    let next = Parts::of(&next);
    if !matches!(next.scheme.as_str(), "http" | "https") {
        return Err(Thrown::error("URL scheme must be a HTTP(S) scheme"));
    }
    if redirects == MAX_REDIRECTS {
        return Err(Thrown::error("redirect count exceeded"));
    }
    if !(next.username.is_empty() && next.password.is_empty()) {
        return Err(Thrown::error(
            "cross origin not allowed for request mode \"cors\"",
        ));
    }
    Ok(next)
}

impl Fetch for Client {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        start(self.clone().run(url.to_owned(), init))
    }
}

/// What a body that is being read holds.
struct State {
    conn: Conn,
    framing: Framing,
    decoder: Decoder,
    /// Where the connection goes back to, and for how many milliseconds.
    pool: Option<(String, f64)>,
    _active: Active,
}

struct Reading {
    client: Client,
    /// `None` while a read holds it, and once the body has ended.
    state: RefCell<Option<State>>,
    stop: Stop,
    url: Parts,
    /// The body fails with its error as it is, as that of `undici.request` does.
    plain: bool,
    /// The connection has been dealt with: the body ended, failed or was given up.
    over: Cell<bool>,
    /// Follows the caller's signal until the body's end has been read: an abort before that
    /// fails the body, whole as it may have arrived.
    following: RefCell<Option<Following>>,
    last: RefCell<Option<Task<Chunk>>>,
    cancelled: Cell<bool>,
}

type Chunk = Result<Option<Vec<u8>>, Thrown>;

impl Reading {
    /// Gives the connection back once the body has all been read.
    fn finish_if_done(&self) {
        let done = self
            .state
            .borrow()
            .as_ref()
            .is_some_and(|s| s.framing.done());
        if done && let Some(state) = self.state.take() {
            self.over.set(true);
            let inner = &self.client.0;
            if let Some((key, keep)) = state.pool
                && !inner.closed.get()
                && !inner.destroyed.get()
                && state.conn.buffer.is_empty()
            {
                let idle = Idle::new(key, state.conn, keep);
                inner.pool.borrow_mut().push(idle);
            }
            // What the decoders miss at the end of their input is the next read's.
            if let Err(error) = state.decoder.end() {
                self.stop.raise(error);
            }
        }
    }

    /// Given up before its end. A body that has all arrived leaves its connection to the next
    /// request; any other is destroyed.
    fn abandon(&self) {
        let state = self.state.take();
        if self.over.replace(true) {
            return;
        }
        let arrived = state.as_ref().is_some_and(|state| {
            let rest = state.framing.arrived(&state.conn);
            rest.is_some_and(|rest| rest.is_empty())
        });
        match state {
            Some(mut state) if arrived => {
                if let Some((key, keep)) = state.pool.take()
                    && !self.client.0.closed.get()
                    && !self.client.0.destroyed.get()
                {
                    state.conn.buffer.clear();
                    let idle = Idle::new(key, state.conn, keep);
                    self.client.0.pool.borrow_mut().push(idle);
                }
            }
            state => {
                drop(state);
                self.client.spare(&self.url);
            }
        }
    }

    async fn next(self: Rc<Self>) -> Chunk {
        loop {
            if self.cancelled.get() {
                return Ok(None);
            }
            if let Some(why) = self.stop.why() {
                return Err(why);
            }
            let Some(mut state) = self.state.take() else {
                return self.end().await;
            };
            let late = || {
                Thrown::coded(
                    "BodyTimeoutError",
                    "Body Timeout Error",
                    "UND_ERR_BODY_TIMEOUT",
                )
            };
            let arrived = async {
                let piece = state.framing.next(&mut state.conn).await?;
                let piece = match piece {
                    Some(piece) => Some(state.decoder.push(piece)?),
                    None => None,
                };
                Ok((piece, state))
            };
            match self.stop.run(BODY_TIMEOUT_MS, late, arrived).await {
                Ok((piece, state)) => {
                    *self.state.borrow_mut() = Some(state);
                    self.finish_if_done();
                    match piece {
                        Some(piece) if piece.is_empty() => {}
                        Some(piece) => return Ok(Some(piece)),
                        None => return self.end().await,
                    }
                }
                Err(_) if self.cancelled.get() => return Ok(None),
                Err(error) => {
                    // The signal's reason as it is; anything else ends a body as `terminated`.
                    let error = match (&error, self.stop.why()) {
                        (_, Some(why)) => why,
                        (e, None) if self.plain || e.name() == "TypeError" => error,
                        (_, None) => Thrown::caused("terminated", error),
                    };
                    if error.name() == "BodyTimeoutError" {
                        self.abandon();
                    }
                    // Failed by the other side, unless it was given up above.
                    self.over.set(true);
                    self.stop.raise(error.clone());
                    return Err(error);
                }
            }
        }
    }
}

impl Reading {
    /// The end of the body, which Node's streams tell on a later tick.
    async fn end(&self) -> Chunk {
        if self.following.borrow().is_some() {
            // From a microtask, so that the tick comes once no microtask is left.
            yield_now().await;
            next_tick().await;
            if let Some(why) = self.stop.why() {
                return Err(why);
            }
            let following = self.following.take();
            drop(following);
        }
        Ok(None)
    }
}

struct NetBody(Rc<Reading>);

impl BodyStream for NetBody {
    fn read(&self) -> Task<Chunk> {
        let reading = self.0.clone();
        let before = reading.last.borrow().clone();
        let mine = start({
            let reading = reading.clone();
            async move {
                // Reads are answered in the order they were asked.
                if let Some(before) = before.filter(|b| !b.is_settled()) {
                    let _ = before.await;
                }
                reading.next().await
            }
        });
        *self.0.last.borrow_mut() = Some(mine.clone());
        mine
    }

    fn cancel(&self) -> Task<Result<(), Thrown>> {
        self.0.cancelled.set(true);
        self.0.stop.raise(Thrown::abort_error());
        self.0.abandon();
        let done = Task::pending();
        done.settle(Ok(()));
        done
    }
}
