//! Node's `http.Server` (26.15.0), as far as the web channel meets it.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::net::ToSocketAddrs;
use std::rc::{Rc, Weak};

use sb_js::date;
use sb_rt::{
    AbortController, AbortReason, Task, TimerHandle, abortable, date_now, set_immediate,
    set_interval, set_timeout, sleep, start,
};
use tokio::sync::Notify;

use super::parser::{Head as ParsedHead, Parser, Refused, Sink};
use super::sock::Sock;

/// `headersTimeout`.
const HEADERS_TIMEOUT_MS: f64 = 60_000.0;
/// `requestTimeout`.
const REQUEST_TIMEOUT_MS: f64 = 300_000.0;
/// `connectionsCheckingInterval`: how often the two above are looked at.
const CHECKING_INTERVAL_MS: f64 = 30_000.0;
/// `keepAliveTimeout` with its buffer.
const KEEP_ALIVE_TIMEOUT_MS: f64 = 6_000.0;
/// A request body holds this much before the socket is no longer read.
const HIGH_WATER_MARK: usize = 64 * 1024;

/// `http.STATUS_CODES`.
pub fn status_text(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        101 => "Switching Protocols",
        102 => "Processing",
        103 => "Early Hints",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        203 => "Non-Authoritative Information",
        204 => "No Content",
        205 => "Reset Content",
        206 => "Partial Content",
        207 => "Multi-Status",
        208 => "Already Reported",
        226 => "IM Used",
        300 => "Multiple Choices",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        305 => "Use Proxy",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        407 => "Proxy Authentication Required",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Payload Too Large",
        414 => "URI Too Long",
        415 => "Unsupported Media Type",
        416 => "Range Not Satisfiable",
        417 => "Expectation Failed",
        418 => "I'm a Teapot",
        421 => "Misdirected Request",
        422 => "Unprocessable Entity",
        423 => "Locked",
        424 => "Failed Dependency",
        425 => "Too Early",
        426 => "Upgrade Required",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        451 => "Unavailable For Legal Reasons",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        505 => "HTTP Version Not Supported",
        506 => "Variant Also Negotiates",
        507 => "Insufficient Storage",
        508 => "Loop Detected",
        509 => "Bandwidth Limit Exceeded",
        510 => "Not Extended",
        511 => "Network Authentication Required",
        _ => "unknown",
    }
}

/// The head of a request.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub method: String,
    /// `req.url`: the request target as it was sent.
    pub url: String,
    /// Names in lower case, values as Node reads them (latin1), in the order they came.
    pub headers: Vec<(String, String)>,
    pub remote_address: Option<String>,
}

impl Request {
    /// `req.headers[name]`: the first of a header Node keeps once, else all joined.
    pub fn header(&self, name: &str) -> Option<String> {
        const ONCE: [&str; 17] = [
            "age",
            "authorization",
            "content-length",
            "content-type",
            "etag",
            "expires",
            "from",
            "host",
            "if-modified-since",
            "if-unmodified-since",
            "last-modified",
            "location",
            "max-forwards",
            "proxy-authorization",
            "referer",
            "retry-after",
            "user-agent",
        ];
        let mut values = self
            .headers
            .iter()
            .filter(|(own, _)| own == name)
            .map(|(_, value)| value.as_str());
        let first = values.next()?;
        if ONCE.contains(&name) || name == "server" {
            return Some(first.to_owned());
        }
        let separator = if name == "cookie" { "; " } else { ", " };
        let mut joined = first.to_owned();
        for value in values {
            joined.push_str(separator);
            joined.push_str(value);
        }
        Some(joined)
    }
}

/// `/(?:^|\W)word(?:$|\W)/i.test(value)`.
fn names_word(value: &str, word: &[u8]) -> bool {
    let value = value.to_ascii_lowercase().into_bytes();
    let part_of_word = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    value.windows(word.len()).enumerate().any(|(at, part)| {
        let before = at.checked_sub(1).and_then(|before| value.get(before));
        part == word && !part_of_word(before) && !part_of_word(value.get(at + word.len()))
    })
}

/// One event of a request body.
#[derive(Debug)]
pub enum BodyEvent {
    Data(Vec<u8>),
    End,
    /// The upload stopped before its end.
    Error,
}

#[derive(Default)]
struct Incoming {
    chunks: RefCell<VecDeque<Vec<u8>>>,
    buffered: Cell<usize>,
    complete: Cell<bool>,
    aborted: Cell<bool>,
    /// Nobody will read it: what comes is dropped.
    dumped: Cell<bool>,
    changed: Notify,
    /// The connection waits for this body to be read.
    drained: Rc<Notify>,
}

/// The body of a request. Clones read the same stream.
#[derive(Clone)]
pub struct Body(Rc<Incoming>);

impl Body {
    fn push(&self, bytes: &[u8]) {
        if !self.0.dumped.get() {
            self.0.chunks.borrow_mut().push_back(bytes.to_vec());
            self.0.buffered.set(self.0.buffered.get() + bytes.len());
            self.0.changed.notify_one();
        }
    }

    fn complete(&self) {
        self.0.complete.set(true);
        self.0.changed.notify_one();
    }

    fn abort(&self) {
        self.0.aborted.set(true);
        self.0.changed.notify_one();
    }

    fn dump(&self) {
        self.0.dumped.set(true);
        self.0.chunks.borrow_mut().clear();
        self.0.buffered.set(0);
        self.0.drained.notify_one();
    }

    pub async fn next(&self) -> BodyEvent {
        loop {
            if self.0.aborted.get() && !self.0.complete.get() {
                return BodyEvent::Error;
            }
            let chunk = self.0.chunks.borrow_mut().pop_front();
            if let Some(chunk) = chunk {
                self.0.buffered.set(self.0.buffered.get() - chunk.len());
                self.0.drained.notify_one();
                return BodyEvent::Data(chunk);
            }
            if self.0.complete.get() {
                return BodyEvent::End;
            }
            self.0.changed.notified().await;
        }
    }
}

struct Head {
    status: u16,
    headers: Vec<(String, String)>,
}

struct Writer {
    sock: Sock,
    /// `useChunkedEncodingByDefault`.
    may_chunk: bool,
    is_head: bool,
    keep_alive: Cell<bool>,
    /// What was written before the socket was this response's; `None` once it is.
    waiting: RefCell<Option<Vec<u8>>>,
    assigned: Task<()>,
    /// `writeHead` was called and its bytes are not out yet.
    head: RefCell<Option<Head>>,
    headers_sent: Cell<bool>,
    /// `res.statusMessage`, which the first `writeHead` sets even when it then throws.
    reason: Cell<Option<&'static str>>,
    chunked: Cell<bool>,
    ended: Cell<bool>,
    destroyed: Cell<bool>,
    finished: Task<()>,
    /// What `setHeader` holds until `writeHead`.
    preset: RefCell<Vec<(String, String)>>,
}

/// `ServerResponse`. Clones are the same response.
#[derive(Clone)]
pub struct Response(Rc<Writer>);

/// What `writeHead` throws on a value a header cannot hold.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("Invalid character in header content [\"{0}\"]")]
pub struct InvalidHeader(pub String);

impl Response {
    /// `res.headersSent`.
    pub fn headers_sent(&self) -> bool {
        self.0.headers_sent.get()
    }

    /// `res.setHeader(name, value)` before the head is written.
    pub fn set_header(&self, name: &str, value: &str) {
        let mut preset = self.0.preset.borrow_mut();
        put_header(&mut preset, name, value);
    }

    /// `res.writeHead(status, headers)`: the bytes leave with the first of the body.
    pub fn write_head(
        &self,
        status: u16,
        headers: &[(String, String)],
    ) -> Result<(), InvalidHeader> {
        if self.0.reason.get().is_none() {
            self.0.reason.set(Some(status_text(status)));
        }
        for (name, value) in headers {
            let valid = value
                .chars()
                .all(|c| c == '\t' || matches!(c, ' '..='~' | '\u{80}'..='\u{ff}'));
            if !valid {
                return Err(InvalidHeader(name.clone()));
            }
        }
        let mut merged = self.0.preset.borrow().clone();
        if merged.is_empty() {
            merged = headers.to_vec();
        } else {
            for (name, value) in headers {
                put_header(&mut merged, name, value);
            }
        }
        *self.0.head.borrow_mut() = Some(Head {
            status,
            headers: merged,
        });
        self.0.headers_sent.set(true);
        Ok(())
    }

    /// The bytes of the head, when they are still to be sent.
    fn take_head(&self) -> Vec<u8> {
        let Some(head) = self.0.head.borrow_mut().take() else {
            return Vec::new();
        };
        let reason = self.0.reason.get().unwrap_or_default();
        let mut out = format!("HTTP/1.1 {} {reason}\r\n", head.status);
        let (mut connection, mut length, mut dated) = (false, false, false);
        for (name, value) in &head.headers {
            if name.eq_ignore_ascii_case("connection") {
                connection = true;
                if value.eq_ignore_ascii_case("close") {
                    self.0.keep_alive.set(false);
                }
            }
            length |= name.eq_ignore_ascii_case("content-length");
            dated |= name.eq_ignore_ascii_case("date");
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        if !dated {
            out.push_str(&format!("Date: {}\r\n", utc_string(date_now())));
        }
        let has_body = !self.0.is_head && !matches!(head.status, 100..=199 | 204 | 304);
        if has_body && !length {
            self.0.chunked.set(self.0.may_chunk);
        }
        if !length && !self.0.may_chunk {
            self.0.keep_alive.set(false);
        }
        if !connection {
            out.push_str(if self.0.keep_alive.get() {
                "Connection: keep-alive\r\nKeep-Alive: timeout=5\r\n"
            } else {
                "Connection: close\r\n"
            });
        }
        if self.0.chunked.get() {
            out.push_str("Transfer-Encoding: chunked\r\n");
        }
        out.push_str("\r\n");
        // Header values are latin1 on the wire.
        out.chars().map(|c| u32::from(c) as u8).collect()
    }

    fn frame(&self, out: &mut Vec<u8>, data: &[u8]) {
        if self.0.is_head || data.is_empty() {
            return;
        }
        if self.0.chunked.get() {
            out.extend(format!("{:x}\r\n", data.len()).into_bytes());
            out.extend_from_slice(data);
            out.extend_from_slice(b"\r\n");
        } else {
            out.extend_from_slice(data);
        }
    }

    /// `res.write(data)`, resolved once the system has it.
    pub async fn write(&self, data: &[u8]) {
        if self.0.ended.get() {
            return;
        }
        let mut out = self.take_head();
        self.frame(&mut out, data);
        self.put(&out);
        let destroyed = self.0.sock.destroyed();
        if abortable(self.0.assigned.clone().into_future(), destroyed)
            .await
            .is_ok()
        {
            self.0.sock.flushed().await;
        }
    }

    /// Bytes for the socket, kept while an earlier response has it.
    fn put(&self, bytes: &[u8]) {
        match self.0.waiting.borrow_mut().as_mut() {
            Some(waiting) => waiting.extend_from_slice(bytes),
            None => self.0.sock.write(bytes),
        }
    }

    /// `res.assignSocket`: this response is next.
    fn assign(&self) {
        let waiting = self.0.waiting.borrow_mut().take();
        self.0.sock.write(&waiting.unwrap_or_default());
        self.0.assigned.settle(());
        if self.0.destroyed.get() {
            self.0.sock.destroy();
        }
        if self.0.ended.get() {
            self.0.finished.settle(());
        }
    }

    /// The head has left, or what follows would not be read as one.
    fn head_is_out(&self) -> bool {
        self.0.headers_sent.get() && self.0.head.borrow().is_none()
    }

    /// `res.end(body)`.
    pub fn end(&self, body: &[u8]) {
        if self.0.ended.replace(true) {
            return;
        }
        let mut out = self.take_head();
        self.frame(&mut out, body);
        if self.0.chunked.get() {
            out.extend_from_slice(b"0\r\n\r\n");
        }
        self.put(&out);
        if self.0.assigned.is_settled() {
            self.0.finished.settle(());
        }
    }

    /// The end of a pipeline whose source failed: the socket is destroyed.
    pub fn destroy(&self) {
        self.0.ended.set(true);
        self.0.destroyed.set(true);
        if self.0.assigned.is_settled() {
            self.0.sock.destroy();
            self.0.finished.settle(());
        }
    }

    pub fn is_destroyed(&self) -> bool {
        self.0.sock.is_destroyed()
    }
}

/// Replaces the header of this name, whatever its case, where it stands; else appends it.
fn put_header(headers: &mut Vec<(String, String)>, name: &str, value: &str) {
    let new = (name.to_owned(), value.to_owned());
    match headers
        .iter_mut()
        .find(|(own, _)| own.eq_ignore_ascii_case(name))
    {
        Some(own) => *own = new,
        None => headers.push(new),
    }
}

/// `date.toUTCString()`, which is what the `Date` header holds.
fn utc_string(now: f64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // `YYYY-MM-DDTHH:mm:ss.sssZ`.
    let iso = date::to_iso_string(now).unwrap_or_default();
    let part = |from: usize, to: usize| iso.get(from..to).unwrap_or_default();
    let day = (now / 86_400_000.0).floor().rem_euclid(7.0) as usize;
    let month = part(5, 7).parse::<usize>().unwrap_or(1);
    format!(
        "{}, {} {} {} {} GMT",
        DAYS.get(day).unwrap_or(&""),
        part(8, 10),
        MONTHS.get(month.wrapping_sub(1)).unwrap_or(&""),
        part(0, 4),
        part(11, 19)
    )
}

/// One request and its response.
#[derive(Clone)]
pub struct Exchange {
    pub req: Rc<Request>,
    pub res: Response,
    pub body: Body,
}

/// Held while a connection is open: the server's `close` waits for all of them.
pub struct ConnectionGuard(Rc<State>);

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.open.set(self.0.open.get() - 1);
        self.0.settle_when_idle();
    }
}

pub type OnRequest = Rc<dyn Fn(Exchange)>;
/// An upgrade request, its socket and what came with it.
pub type OnUpgrade = Rc<dyn Fn(Request, Sock, Vec<u8>, ConnectionGuard)>;

struct State {
    closing: AbortController,
    open: Cell<usize>,
    closed: RefCell<Vec<Task<()>>>,
    connections: RefCell<Vec<Weak<Connection>>>,
    /// Looks for requests that take too long.
    checking: RefCell<Option<TimerHandle>>,
    port: u16,
    #[cfg(any(test, feature = "test-hooks"))]
    address: std::net::IpAddr,
}

impl State {
    fn connections(&self) -> Vec<Rc<Connection>> {
        let mut list = self.connections.borrow_mut();
        list.retain(|connection| connection.strong_count() > 0);
        list.iter().filter_map(Weak::upgrade).collect()
    }

    fn settle_when_idle(&self) {
        if self.closing.signal().aborted() && self.open.get() == 0 {
            for waiting in self.closed.take() {
                waiting.settle(());
            }
        }
    }
}

/// A listening server.
#[derive(Clone)]
pub struct Server(Rc<State>);

/// `listen`'s error.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ListenError(pub String);

impl Server {
    pub fn listen(
        port: u16,
        host: &str,
        on_request: OnRequest,
        on_upgrade: OnUpgrade,
    ) -> Result<Self, ListenError> {
        Self::listen_with(port, host, on_request, on_upgrade, false)
    }

    /// A server with no `upgrade` listener, which answers an upgrade request as any other.
    pub fn listen_without_upgrade(
        port: u16,
        host: &str,
        on_request: OnRequest,
    ) -> Result<Self, ListenError> {
        Self::listen_with(port, host, on_request, Rc::new(|_, _, _, _| {}), true)
    }

    fn listen_with(
        port: u16,
        host: &str,
        on_request: OnRequest,
        on_upgrade: OnUpgrade,
        ignores_upgrade: bool,
    ) -> Result<Self, ListenError> {
        let bare = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host);
        let not_found = || ListenError(format!("getaddrinfo ENOTFOUND {host}"));
        let address = (bare, port)
            .to_socket_addrs()
            .map_err(|_| not_found())?
            .next()
            .ok_or_else(not_found)?;
        let failed = |error: std::io::Error| {
            let (code, reason) = match error.kind() {
                std::io::ErrorKind::AddrInUse => ("EADDRINUSE", "address already in use"),
                std::io::ErrorKind::AddrNotAvailable => ("EADDRNOTAVAIL", "address not available"),
                std::io::ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
                _ => return ListenError(error.to_string()),
            };
            ListenError(format!("listen {code}: {reason} {}:{port}", address.ip()))
        };
        let listener = std::net::TcpListener::bind(address).map_err(failed)?;
        listener.set_nonblocking(true).map_err(failed)?;
        let bound = listener.local_addr().map_err(failed)?;
        let port = bound.port();
        let listener = tokio::net::TcpListener::from_std(listener).map_err(failed)?;
        let state = Rc::new(State {
            closing: AbortController::new(),
            open: Cell::new(0),
            closed: RefCell::default(),
            connections: RefCell::default(),
            checking: RefCell::default(),
            port,
            #[cfg(any(test, feature = "test-hooks"))]
            address: bound.ip(),
        });
        let checked = Rc::downgrade(&state);
        let checking = set_interval(CHECKING_INTERVAL_MS, move || {
            for connection in checked.upgrade().iter().flat_map(|s| s.connections()) {
                connection.check_time();
            }
        });
        checking.unref();
        *state.checking.borrow_mut() = Some(checking);
        let accepting = state.clone();
        drop(start(async move {
            let signal = accepting.closing.signal();
            loop {
                let Ok(accepted) = abortable(listener.accept(), signal).await else {
                    break;
                };
                let Ok((stream, peer)) = accepted else {
                    sleep(100.0).await;
                    continue;
                };
                let Ok(sock) = Sock::new(stream) else {
                    continue;
                };
                accepting.open.set(accepting.open.get() + 1);
                let guard = ConnectionGuard(accepting.clone());
                let connection = Rc::new(Connection {
                    sock,
                    remote_address: Some(peer.ip().to_string()),
                    on_request: on_request.clone(),
                    current: RefCell::default(),
                    waiting: RefCell::default(),
                    bodies: RefCell::default(),
                    upgrade: RefCell::default(),
                    drained: Rc::default(),
                    idle: RefCell::default(),
                    message_start: Cell::new(Some(date_now())),
                    head_read: Cell::new(false),
                    received: Cell::new(false),
                });
                accepting
                    .connections
                    .borrow_mut()
                    .push(Rc::downgrade(&connection));
                let parser = Parser::ignoring_upgrade(ignores_upgrade);
                drop(start(connection.run(parser, guard, on_upgrade.clone())));
            }
        }));
        Ok(Self(state))
    }

    /// The bound port: `server.address().port`.
    pub fn port(&self) -> u16 {
        self.0.port
    }

    /// `server.address().address`.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn address(&self) -> std::net::IpAddr {
        self.0.address
    }

    /// `server.closeAllConnections()`: whatever they are doing.
    pub fn close_all_connections(&self) {
        for connection in self.0.connections() {
            connection.sock.destroy();
        }
    }

    /// `server.close()`: no more connections, idle ones end; settled when all are gone.
    pub fn close(&self) -> Task<()> {
        let closed = Task::pending();
        self.0.closed.borrow_mut().push(closed.clone());
        self.0.closing.abort(AbortReason::Aborted);
        if let Some(checking) = self.0.checking.borrow_mut().take() {
            checking.clear();
        }
        // `closeIdleConnections`.
        for connection in self.0.connections() {
            if connection.is_idle() {
                connection.sock.destroy();
            }
        }
        self.0.settle_when_idle();
        closed
    }
}

/// An accepted socket and the exchanges on it.
struct Connection {
    sock: Sock,
    remote_address: Option<String>,
    on_request: OnRequest,
    /// The response that has the socket, and those that wait for it.
    current: RefCell<Option<Response>>,
    waiting: RefCell<VecDeque<Response>>,
    /// The bodies of the requests not answered yet; the last one is being received.
    bodies: RefCell<VecDeque<Body>>,
    upgrade: RefCell<Option<Request>>,
    drained: Rc<Notify>,
    /// Set after an answer, until the next request.
    idle: RefCell<Option<TimerHandle>>,
    /// When the message being received began; `None` between two messages.
    message_start: Cell<Option<f64>>,
    head_read: Cell<bool>,
    received: Cell<bool>,
}

impl Sink for Rc<Connection> {
    fn begin(&mut self) {
        self.received.set(true);
        self.head_read.set(false);
        self.message_start.set(Some(date_now()));
    }

    fn head(&mut self, head: ParsedHead) {
        self.head_read.set(true);
        if self.sock.is_destroyed() {
            return;
        }
        if let Some(idle) = self.idle.borrow_mut().take() {
            idle.clear();
        }
        let request = Request {
            method: head.method,
            url: head.url,
            headers: head.headers,
            remote_address: self.remote_address.clone(),
        };
        if head.upgrade {
            *self.upgrade.borrow_mut() = Some(request);
            return;
        }
        self.dispatch(request, head.version, head.keep_alive);
    }

    fn data(&mut self, bytes: &[u8]) {
        if let Some(body) = self.receiving() {
            body.push(bytes);
        }
    }

    fn complete(&mut self) {
        self.message_start.set(None);
        if let Some(body) = self.receiving() {
            body.complete();
        }
    }
}

impl Connection {
    /// The body of the message being received, unless that message asks for another protocol.
    fn receiving(&self) -> Option<Body> {
        if self.upgrade.borrow().is_some() {
            return None;
        }
        let last = self.bodies.borrow().back().cloned();
        last.filter(|body| !body.0.complete.get())
    }

    /// `parserOnIncoming`.
    fn dispatch(self: &Rc<Self>, request: Request, version: (u8, u8), keep_alive: bool) {
        let chunks = request.header("te");
        let first = self.current.borrow().is_none();
        let response = Response(Rc::new(Writer {
            sock: self.sock.clone(),
            may_chunk: (version.0 >= 1 && version.1 >= 1)
                || chunks.is_some_and(|te| names_word(&te, b"chunked")),
            is_head: request.method == "HEAD",
            keep_alive: Cell::new(keep_alive),
            preset: RefCell::default(),
            waiting: RefCell::new(Some(Vec::new())),
            assigned: Task::pending(),
            head: RefCell::default(),
            headers_sent: Cell::new(false),
            reason: Cell::default(),
            chunked: Cell::new(false),
            ended: Cell::new(false),
            destroyed: Cell::new(false),
            finished: Task::pending(),
        }));
        let body = Body(Rc::new(Incoming {
            drained: self.drained.clone(),
            ..Incoming::default()
        }));
        self.bodies.borrow_mut().push_back(body.clone());
        if first {
            *self.current.borrow_mut() = Some(response.clone());
            response.assign();
        } else {
            self.waiting.borrow_mut().push_back(response.clone());
        }
        let (connection, done) = (self.clone(), response.clone());
        drop(start(async move {
            done.0.finished.clone().await;
            done.0.sock.flushed().await;
            connection.answered(&done).await;
        }));

        let exchange = Exchange {
            req: Rc::new(request),
            res: response.clone(),
            body,
        };
        if version == (1, 1) {
            if exchange.req.header("host").is_none() {
                // `requireHostHeader`.
                let _ = response.write_head(400, &[("Connection".to_owned(), "close".to_owned())]);
                return response.end(b"");
            }
            if let Some(expect) = exchange.req.header("expect") {
                if !names_word(&expect, b"100-continue") {
                    let _ = response.write_head(417, &[]);
                    return response.end(b"");
                }
                response.put(b"HTTP/1.1 100 Continue\r\n\r\n");
            }
        }
        (self.on_request)(exchange);
    }

    /// `resOnFinish`.
    async fn answered(&self, response: &Response) {
        let body = self.bodies.borrow_mut().pop_front();
        if let Some(body) = body {
            body.dump();
        }
        *self.current.borrow_mut() = None;
        if self.sock.is_destroyed() {
            return;
        }
        if !response.0.keep_alive.get() {
            // `destroySoon`: what is queued still leaves.
            self.sock.end();
            self.sock.flushed().await;
            self.sock.destroy();
            return;
        }
        let next = self.waiting.borrow_mut().pop_front();
        match next {
            Some(next) => {
                *self.current.borrow_mut() = Some(next.clone());
                next.assign();
            }
            None => self.wait_idle(),
        }
    }

    /// Starts the time a kept connection has for its next request.
    fn wait_idle(&self) {
        let sock = self.sock.clone();
        let timer = set_timeout(KEEP_ALIVE_TIMEOUT_MS, move || sock.destroy());
        if let Some(earlier) = self.idle.borrow_mut().replace(timer) {
            earlier.clear();
        }
    }

    /// Received nothing yet, or between two messages with nothing left to answer.
    fn is_idle(&self) -> bool {
        let between = self.message_start.get().is_none() || !self.received.get();
        between
            && self
                .current
                .borrow()
                .as_ref()
                .is_none_or(|response| response.0.ended.get())
    }

    /// `checkConnections`.
    fn check_time(&self) {
        let Some(started) = self.message_start.get() else {
            return;
        };
        let taken = date_now() - started;
        if taken > REQUEST_TIMEOUT_MS || (!self.head_read.get() && taken > HEADERS_TIMEOUT_MS) {
            self.fail(408);
        }
    }

    /// `socketOnError`: the refusal is written unless a response has begun, and the socket goes.
    fn fail(&self, status: u16) {
        let begun = self
            .current
            .borrow()
            .as_ref()
            .is_some_and(Response::head_is_out);
        if !begun {
            let reason = status_text(status);
            let out = format!("HTTP/1.1 {status} {reason}\r\nConnection: close\r\n\r\n");
            self.sock.write(out.as_bytes());
        }
        self.sock.destroy();
    }

    fn is_full(&self) -> bool {
        let last = self.bodies.borrow().back().cloned();
        last.is_some_and(|body| body.0.buffered.get() >= HIGH_WATER_MARK)
    }

    async fn run(
        self: Rc<Self>,
        mut parser: Parser,
        guard: ConnectionGuard,
        on_upgrade: OnUpgrade,
    ) {
        loop {
            while self.is_full() {
                let drained = self.drained.notified();
                if abortable(drained, self.sock.destroyed()).await.is_err() {
                    break;
                }
            }
            let Some(bytes) = self.sock.read().await else {
                if !self.sock.is_destroyed() {
                    self.ended(&parser).await;
                }
                break;
            };
            if self.idle.borrow().is_some() {
                self.wait_idle();
            }
            match parser.execute(&bytes, &mut self.clone()) {
                Err(Refused(status)) => {
                    if !self.sock.is_destroyed() {
                        self.fail(status);
                    }
                }
                Ok(None) => {}
                Ok(Some(taken)) => {
                    let request = self.upgrade.borrow_mut().take();
                    match request {
                        Some(request) if request.method != "CONNECT" => {
                            let rest = bytes.get(taken..).unwrap_or_default().to_vec();
                            on_upgrade(request, self.sock.clone(), rest, guard);
                            return;
                        }
                        // Nobody listens for `connect`.
                        _ => self.sock.destroy(),
                    }
                }
            }
            // The next bytes, or the end, are seen in a later turn.
            set_immediate().await;
        }
        // `abortIncoming`.
        for body in self.bodies.borrow().iter() {
            body.abort();
        }
        // `abortOutgoing`: nothing waits for an answer that has nowhere to go.
        let waiting = self.waiting.take();
        for response in self.current.borrow().iter().chain(&waiting) {
            response.0.finished.settle(());
        }
        if let Some(idle) = self.idle.borrow_mut().take() {
            idle.clear();
        }
    }

    /// `socketOnEnd`: the other side sends no more, and gets nothing that is not queued yet.
    async fn ended(&self, parser: &Parser) {
        match parser.finish() {
            Err(Refused(status)) => self.fail(status),
            Ok(()) => {
                self.sock.end();
                self.sock.flushed().await;
                self.sock.destroy();
            }
        }
    }
}

#[cfg(test)]
// Test code may unwrap.
#[allow(clippy::unwrap_used)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    use super::*;

    /// Resolves to the time from now to the end of a connection on which `sent` was written.
    fn lasts(port: u16, sent: &'static str) -> Task<f64> {
        start(async move {
            let began = date_now();
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            stream.write_all(sent.as_bytes()).await.unwrap();
            let mut answer = Vec::new();
            let _ = stream.read_to_end(&mut answer).await;
            date_now() - began
        })
    }

    #[test]
    fn a_body_nobody_reads_stops_the_socket_from_being_read() {
        const SIZE: usize = 4 * 1024 * 1024;
        sb_rt::run(async {
            let kept: Rc<RefCell<Option<Exchange>>> = Rc::default();
            let keep = kept.clone();
            let on_request: OnRequest =
                Rc::new(move |exchange| *keep.borrow_mut() = Some(exchange));
            let on_upgrade: OnUpgrade = Rc::new(|_, _, _, _| {});
            let server = Server::listen(0, "127.0.0.1", on_request, on_upgrade).unwrap();
            let port = server.port();
            let sending = start(async move {
                let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                let head = format!("POST / HTTP/1.1\r\nHost: a\r\nContent-Length: {SIZE}\r\n\r\n");
                stream.write_all(head.as_bytes()).await.unwrap();
                stream.write_all(&vec![b'x'; SIZE]).await.unwrap();
                Rc::new(stream)
            });
            sleep(300.0).await;
            let exchange = kept.borrow_mut().take().unwrap();
            let held = exchange.body.0.buffered.get();
            assert!((HIGH_WATER_MARK..SIZE / 2).contains(&held), "{held}");
            // Read, all of it comes.
            let mut read = 0;
            while let BodyEvent::Data(bytes) = exchange.body.next().await {
                read += bytes.len();
            }
            assert_eq!(read, SIZE);
            drop(sending.await);
        })
        .unwrap();
    }

    #[test]
    fn a_request_that_takes_too_long_is_refused() {
        const PARTIAL_HEAD: &str = "GET /";
        const PARTIAL_BODY: &str = "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\n\r\nab";
        sb_rt::run(async {
            let on_request: OnRequest = Rc::new(|_| {});
            let on_upgrade: OnUpgrade = Rc::new(|_, _, _, _| {});
            for (sent, limit) in [
                ("", HEADERS_TIMEOUT_MS),
                (PARTIAL_HEAD, HEADERS_TIMEOUT_MS),
                (PARTIAL_BODY, REQUEST_TIMEOUT_MS),
            ] {
                let server =
                    Server::listen(0, "127.0.0.1", on_request.clone(), on_upgrade.clone()).unwrap();
                let mut stream = TcpStream::connect(("127.0.0.1", server.port()))
                    .await
                    .unwrap();
                stream.write_all(sent.as_bytes()).await.unwrap();
                sleep(100.0).await;
                let connection = server.0.connections().pop().unwrap();
                // As if it had begun that long ago, less a while and then not.
                connection
                    .message_start
                    .set(Some(date_now() - limit + 50_000.0));
                connection.check_time();
                assert!(!connection.sock.is_destroyed(), "{sent:?}");
                connection.message_start.set(Some(date_now() - limit - 1.0));
                connection.check_time();
                let mut answer = String::new();
                // Ends the reading below when the refusal does not.
                let sock = connection.sock.clone();
                let late = set_timeout(5000.0, move || sock.destroy());
                stream.read_to_string(&mut answer).await.unwrap();
                late.clear();
                let expected = "HTTP/1.1 408 Request Timeout\r\nConnection: close\r\n\r\n";
                assert_eq!(answer, expected, "{sent:?}");
            }
        })
        .unwrap();
    }

    #[test]
    fn close_ends_idle_connections_and_leaves_the_others_their_idle_time() {
        sb_rt::run(async {
            let on_request: OnRequest = Rc::new(|exchange| {
                let wait = if exchange.req.url == "/slow" {
                    600.0
                } else {
                    0.0
                };
                drop(start(async move {
                    sleep(wait).await;
                    let _ = exchange.res.write_head(200, &[]);
                    exchange.res.end(b"x");
                }));
            });
            let on_upgrade: OnUpgrade = Rc::new(|_, _, _, _| {});
            let server = Server::listen(0, "127.0.0.1", on_request, on_upgrade).unwrap();
            let port = server.port();
            let idle = lasts(port, "GET / HTTP/1.1\r\nHost: a\r\n\r\n");
            let silent = lasts(port, "");
            let slow = lasts(port, "GET /slow HTTP/1.1\r\nHost: a\r\n\r\n");
            let partial = lasts(
                port,
                "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\n\r\nab",
            );
            sleep(300.0).await;
            let closed = server.close();
            assert!(idle.await < 3000.0);
            assert!(silent.await < 3000.0);
            assert!(!closed.is_settled());
            // The answer comes after `close`; the connection then waits for another request.
            assert!(slow.await >= 6000.0);
            assert!(partial.await >= 5900.0);
            closed.await;
        })
        .unwrap();
    }
}
