//! Node's `http.Server` (26.15.0), as far as the web channel meets it.

use std::cell::{Cell, RefCell};
use std::net::ToSocketAddrs;
use std::rc::Rc;

use sb_js::date;
use sb_rt::{AbortController, AbortReason, Task, abortable, date_now, race, sleep, start};

use super::sock::Sock;

/// `maxHeaderSize`.
const MAX_HEADER_SIZE: usize = 16 * 1024;
/// `headersTimeout`.
const HEADERS_TIMEOUT_MS: f64 = 60_000.0;
/// `keepAliveTimeout` with its buffer.
const KEEP_ALIVE_TIMEOUT_MS: f64 = 6_000.0;

const METHODS: [&str; 35] = [
    "DELETE",
    "GET",
    "HEAD",
    "POST",
    "PUT",
    "CONNECT",
    "OPTIONS",
    "TRACE",
    "COPY",
    "LOCK",
    "MKCOL",
    "MOVE",
    "PROPFIND",
    "PROPPATCH",
    "SEARCH",
    "UNLOCK",
    "BIND",
    "REBIND",
    "UNBIND",
    "ACL",
    "REPORT",
    "MKACTIVITY",
    "CHECKOUT",
    "MERGE",
    "M-SEARCH",
    "NOTIFY",
    "SUBSCRIBE",
    "UNSUBSCRIBE",
    "PATCH",
    "PURGE",
    "MKCALENDAR",
    "LINK",
    "UNLINK",
    "SOURCE",
    "QUERY",
];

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

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|b| char::from(*b)).collect()
}

/// The head of a request.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub method: String,
    /// `req.url`: the request target as it was sent.
    pub url: String,
    pub http11: bool,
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

    fn has_token(&self, name: &str, token: &str) -> bool {
        self.header(name).is_some_and(|value| {
            value
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case(token))
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    /// This many bytes of a plain body are left.
    Length(u64),
    ChunkSize,
    ChunkData(u64),
    ChunkEnd,
    Trailers,
    Done,
    Broken,
}

struct Reader {
    buffer: Vec<u8>,
    framing: Framing,
}

/// One event of a request body.
#[derive(Debug)]
pub enum BodyEvent {
    Data(Vec<u8>),
    End,
    /// The upload stopped before its end.
    Error,
}

/// The body of a request. Clones read the same stream.
#[derive(Clone)]
pub struct Body {
    sock: Sock,
    reader: Rc<RefCell<Reader>>,
}

fn line(buffer: &mut Vec<u8>) -> Option<Vec<u8>> {
    let end = buffer.windows(2).position(|pair| pair == b"\r\n")?;
    let mut taken: Vec<u8> = buffer.drain(..end + 2).collect();
    taken.truncate(end);
    Some(taken)
}

impl Body {
    /// What the buffer holds of the body; `None` when more bytes are needed.
    fn parse(reader: &mut Reader) -> Option<BodyEvent> {
        loop {
            match reader.framing {
                Framing::Done => return Some(BodyEvent::End),
                Framing::Broken => return Some(BodyEvent::Error),
                Framing::Length(0) => reader.framing = Framing::Done,
                Framing::Length(left) | Framing::ChunkData(left) if left > 0 => {
                    if reader.buffer.is_empty() {
                        return None;
                    }
                    let take = usize::try_from(left)
                        .unwrap_or(usize::MAX)
                        .min(reader.buffer.len());
                    let data = reader.buffer.drain(..take).collect();
                    let left = left - take as u64;
                    reader.framing = match reader.framing {
                        Framing::Length(_) => Framing::Length(left),
                        _ => Framing::ChunkData(left),
                    };
                    return Some(BodyEvent::Data(data));
                }
                Framing::Length(_) | Framing::ChunkData(_) => reader.framing = Framing::ChunkEnd,
                Framing::ChunkEnd => {
                    if reader.buffer.len() < 2 {
                        return None;
                    }
                    let end: Vec<u8> = reader.buffer.drain(..2).collect();
                    reader.framing = if end == b"\r\n" {
                        Framing::ChunkSize
                    } else {
                        Framing::Broken
                    };
                }
                Framing::ChunkSize => {
                    let Some(line) = line(&mut reader.buffer) else {
                        if reader.buffer.len() > MAX_HEADER_SIZE {
                            reader.framing = Framing::Broken;
                            continue;
                        }
                        return None;
                    };
                    let size = line.split(|b| *b == b';').next().unwrap_or_default();
                    let size = std::str::from_utf8(size)
                        .ok()
                        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()))
                        .and_then(|s| u64::from_str_radix(s, 16).ok());
                    reader.framing = match size {
                        Some(0) => Framing::Trailers,
                        Some(size) => Framing::ChunkData(size),
                        None => Framing::Broken,
                    };
                }
                Framing::Trailers => {
                    let line = line(&mut reader.buffer)?;
                    if line.is_empty() {
                        reader.framing = Framing::Done;
                    }
                }
            }
        }
    }

    pub async fn next(&self) -> BodyEvent {
        loop {
            let parsed = Self::parse(&mut self.reader.borrow_mut());
            if let Some(event) = parsed {
                return event;
            }
            match self.sock.read().await {
                Some(bytes) => self.reader.borrow_mut().buffer.extend(bytes),
                None => {
                    self.reader.borrow_mut().framing = Framing::Broken;
                    return BodyEvent::Error;
                }
            }
        }
    }
}

struct Head {
    status: u16,
    headers: Vec<(String, String)>,
}

struct Writer {
    sock: Sock,
    http11: bool,
    is_head: bool,
    keep_alive: Cell<bool>,
    /// `writeHead` was called and its bytes are not out yet.
    head: RefCell<Option<Head>>,
    headers_sent: Cell<bool>,
    /// `res.statusMessage`, which the first `writeHead` sets even when it then throws.
    reason: Cell<Option<&'static str>>,
    chunked: Cell<bool>,
    ended: Cell<bool>,
    finished: Task<()>,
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
        *self.0.head.borrow_mut() = Some(Head {
            status,
            headers: headers.to_vec(),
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
            if self.0.http11 {
                self.0.chunked.set(true);
            } else {
                self.0.keep_alive.set(false);
            }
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
        self.0.sock.write(&out);
        self.0.sock.flushed().await;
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
        self.0.sock.write(&out);
        self.0.finished.settle(());
    }

    /// The end of a pipeline whose source failed: the socket is destroyed.
    pub fn destroy(&self) {
        self.0.ended.set(true);
        self.0.sock.destroy();
        self.0.finished.settle(());
    }

    pub fn is_destroyed(&self) -> bool {
        self.0.sock.is_destroyed()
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
    port: u16,
    #[cfg(any(test, feature = "test-hooks"))]
    address: std::net::IpAddr,
}

impl State {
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
            port,
            #[cfg(any(test, feature = "test-hooks"))]
            address: bound.ip(),
        });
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
                drop(start(connection(
                    sock,
                    Some(peer.ip().to_string()),
                    guard,
                    on_request.clone(),
                    on_upgrade.clone(),
                )));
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

    /// `server.close()`: no more connections, idle ones end; settled when all are gone.
    pub fn close(&self) -> Task<()> {
        let closed = Task::pending();
        self.0.closed.borrow_mut().push(closed.clone());
        self.0.closing.abort(AbortReason::Aborted);
        self.0.settle_when_idle();
        closed
    }
}

enum Parsed {
    Request(Box<Request>, Framing, usize),
    Partial,
    Refused(u16),
}

fn parse_head(buffer: &[u8]) -> Parsed {
    let mut headers = vec![httparse::EMPTY_HEADER; 2000];
    let mut request = httparse::Request::new(&mut headers);
    let used = match request.parse(buffer) {
        Ok(httparse::Status::Complete(used)) => used,
        Ok(httparse::Status::Partial) => {
            return if buffer.len() > MAX_HEADER_SIZE {
                Parsed::Refused(431)
            } else {
                Parsed::Partial
            };
        }
        Err(_) => return Parsed::Refused(400),
    };
    if used > MAX_HEADER_SIZE {
        return Parsed::Refused(431);
    }
    let (Some(method), Some(target), Some(version)) =
        (request.method, request.path, request.version)
    else {
        return Parsed::Refused(400);
    };
    if !METHODS.contains(&method) {
        return Parsed::Refused(400);
    }
    let head = Request {
        method: method.to_owned(),
        url: latin1(target.as_bytes()),
        http11: version == 1,
        headers: request
            .headers
            .iter()
            .map(|h| (h.name.to_ascii_lowercase(), latin1(h.value)))
            .collect(),
        remote_address: None,
    };
    let mut lengths = head.headers.iter().filter(|(n, _)| n == "content-length");
    let length = lengths.next().map(|(_, v)| v.as_str());
    let encoding = head.header("transfer-encoding");
    let framing = match (length, encoding) {
        (Some(_), Some(_)) => return Parsed::Refused(400),
        (Some(length), None) => {
            let same = lengths.all(|(_, v)| v == length);
            let digits = !length.is_empty() && length.bytes().all(|b| b.is_ascii_digit());
            match length.parse::<u64>() {
                Ok(length) if same && digits => Framing::Length(length),
                _ => return Parsed::Refused(400),
            }
        }
        (None, Some(encoding)) => {
            let last = encoding.split(',').next_back().unwrap_or_default();
            if !last.trim().eq_ignore_ascii_case("chunked") {
                return Parsed::Refused(400);
            }
            Framing::ChunkSize
        }
        (None, None) => Framing::Done,
    };
    Parsed::Request(Box::new(head), framing, used)
}

/// The answer of a request the parser or the server itself refuses; the socket then closes.
fn refuse(sock: &Sock, status: u16) {
    let out = format!(
        "HTTP/1.1 {status} {}\r\nConnection: close\r\n\r\n",
        status_text(status)
    );
    sock.write(out.as_bytes());
    sock.end();
}

/// Reads the next head into `buffer`; `None` when the connection is done with.
async fn next_head(
    sock: &Sock,
    buffer: &mut Vec<u8>,
    state: &State,
    first: bool,
) -> Option<(Box<Request>, Framing)> {
    let started = date_now();
    loop {
        // Empty lines before a request line are skipped.
        while buffer.first().is_some_and(|b| matches!(b, b'\r' | b'\n')) {
            buffer.remove(0);
        }
        match parse_head(buffer) {
            Parsed::Request(request, framing, used) => {
                buffer.drain(..used);
                return Some((request, framing));
            }
            Parsed::Refused(status) => {
                refuse(sock, status);
                return None;
            }
            Parsed::Partial => {}
        }
        let idle = buffer.is_empty() && !first;
        let limit = if idle {
            KEEP_ALIVE_TIMEOUT_MS
        } else {
            HEADERS_TIMEOUT_MS - (date_now() - started)
        };
        let reading = {
            let sock = sock.clone();
            let closing = state.closing.signal().clone();
            let empty = buffer.is_empty();
            start(async move {
                if empty {
                    abortable(sock.read(), &closing).await.ok().flatten()
                } else {
                    sock.read().await
                }
            })
        };
        let timeout = start(async move {
            sleep(limit.max(0.0)).await;
            None::<Vec<u8>>
        });
        let won = race(vec![reading, timeout]).await;
        match won.value {
            Some(bytes) => buffer.extend(bytes),
            None => {
                if won.index == 1 && !idle {
                    refuse(sock, 408);
                } else {
                    sock.destroy();
                }
                return None;
            }
        }
    }
}

async fn connection(
    sock: Sock,
    remote_address: Option<String>,
    guard: ConnectionGuard,
    on_request: OnRequest,
    on_upgrade: OnUpgrade,
) {
    let state = guard.0.clone();
    let mut buffer = Vec::new();
    let mut first = true;
    loop {
        let Some((mut request, framing)) = next_head(&sock, &mut buffer, &state, first).await
        else {
            break;
        };
        first = false;
        request.remote_address.clone_from(&remote_address);
        if request.method == "CONNECT" {
            sock.destroy();
            break;
        }
        if request.has_token("connection", "upgrade") && request.header("upgrade").is_some() {
            on_upgrade(*request, sock, buffer, guard);
            return;
        }
        let keep_alive = if request.http11 {
            !request.has_token("connection", "close")
        } else {
            request.has_token("connection", "keep-alive")
        };
        let response = Response(Rc::new(Writer {
            sock: sock.clone(),
            http11: request.http11,
            is_head: request.method == "HEAD",
            keep_alive: Cell::new(keep_alive),
            head: RefCell::default(),
            headers_sent: Cell::new(false),
            reason: Cell::default(),
            chunked: Cell::new(false),
            ended: Cell::new(false),
            finished: Task::pending(),
        }));
        let body = Body {
            sock: sock.clone(),
            reader: Rc::new(RefCell::new(Reader {
                buffer: std::mem::take(&mut buffer),
                framing,
            })),
        };
        let exchange = Exchange {
            req: Rc::new(*request),
            res: response.clone(),
            body: body.clone(),
        };
        let request = exchange.req.clone();
        if request.http11 && request.header("host").is_none() {
            // `requireHostHeader`.
            let _ = response.write_head(400, &[("Connection".to_owned(), "close".to_owned())]);
            response.end(b"");
        } else {
            match request.header("expect") {
                Some(expect) if request.http11 => {
                    if expect.eq_ignore_ascii_case("100-continue") {
                        sock.write(b"HTTP/1.1 100 Continue\r\n\r\n");
                        on_request(exchange);
                    } else {
                        let _ = response.write_head(417, &[]);
                        response.end(b"");
                    }
                }
                _ => on_request(exchange),
            }
        }
        response.0.finished.clone().await;
        if !response.0.keep_alive.get() || sock.is_destroyed() {
            break;
        }
        // What the handler did not read of the body is discarded.
        loop {
            match body.next().await {
                BodyEvent::Data(_) => {}
                BodyEvent::End => break,
                BodyEvent::Error => {
                    sock.destroy();
                    return;
                }
            }
        }
        buffer = std::mem::take(&mut body.reader.borrow_mut().buffer);
        if state.closing.signal().aborted() && buffer.is_empty() {
            break;
        }
    }
    // `destroySoon`: what is queued still leaves.
    sock.end();
}
