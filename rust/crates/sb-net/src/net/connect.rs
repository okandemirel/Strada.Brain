//! Sockets: the lookup, the connection to an address, TLS and the CONNECT tunnel.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use rustls::pki_types::ServerName;
use sb_js::json::Value;
use sb_rt::{AbortController, AbortReason, abortable, set_timeout, start};
use sb_security::security::browser_security::{
    LookupAnswer, LookupOptions, PinnedLookup, ResolvedAddress, ip_family, lookup_all,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::net::http1::{Dialect, read_head};
use crate::net::thrown::{ErrorInfo, Thrown};
use crate::net::tls::{
    Head, Sniffed, disconnected_before_tls, request_error, tls_error, warn_if_unchecked,
};

pub trait IoStream: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin> IoStream for T {}

/// A stream and what was read of it and not yet used.
pub(crate) struct Conn {
    pub io: Box<dyn IoStream>,
    pub buffer: Vec<u8>,
    /// A reset of the connection counts as its end.
    pub reset_ends: bool,
}

impl Conn {
    pub(crate) fn new(io: impl IoStream + 'static) -> Self {
        Self {
            io: Box::new(io),
            buffer: Vec::new(),
            reset_ends: false,
        }
    }

    /// Whether the end of the stream is here now; what else is here stays in the buffer.
    pub(crate) fn at_end(&mut self) -> bool {
        let mut probe = [0; 512];
        let mut read = ReadBuf::new(&mut probe);
        let mut context = Context::from_waker(Waker::noop());
        match Pin::new(&mut self.io).poll_read(&mut context, &mut read) {
            Poll::Ready(Ok(())) if read.filled().is_empty() => true,
            Poll::Ready(Ok(())) => {
                self.buffer.extend_from_slice(read.filled());
                false
            }
            Poll::Ready(Err(_)) => true,
            Poll::Pending => false,
        }
    }

    /// Reads more into the buffer; `false` at the end of the stream.
    pub(crate) async fn fill(&mut self) -> Result<bool, Thrown> {
        let mut chunk = vec![0; 64 * 1024];
        let read = match self.io.read(&mut chunk).await {
            Err(e) if self.reset_ends && e.kind() == io::ErrorKind::ConnectionReset => 0,
            read => read.map_err(socket_error)?,
        };
        self.buffer.extend(chunk.into_iter().take(read));
        Ok(read > 0)
    }

    /// Exactly `n` bytes, or `None` where the stream ends first.
    pub(crate) async fn take(&mut self, n: usize) -> Result<Option<Vec<u8>>, Thrown> {
        while self.buffer.iter().as_slice().get(..n).is_none() {
            if !self.fill().await? {
                return Ok(None);
            }
        }
        Ok(Some(self.buffer.drain(..n).collect()))
    }

    pub(crate) async fn write(&mut self, bytes: &[u8]) -> Result<(), Thrown> {
        self.io.write_all(bytes).await.map_err(socket_error)?;
        self.io.flush().await.map_err(socket_error)
    }
}

/// `SocketError: other side closed`.
pub(crate) fn other_side_closed() -> Thrown {
    Thrown::coded("SocketError", "other side closed", "UND_ERR_SOCKET")
}

/// `SocketError: bad response`, for a 100 nobody asked for.
pub(crate) fn bad_response() -> Thrown {
    Thrown::coded("SocketError", "bad response", "UND_ERR_SOCKET")
}

/// Node's name for an `errno`, as `node_fs` words it.
fn errno_name(error: &io::Error) -> String {
    use io::ErrorKind as Kind;
    let network = match error.kind() {
        Kind::ConnectionRefused => Some("ECONNREFUSED"),
        Kind::ConnectionReset => Some("ECONNRESET"),
        Kind::ConnectionAborted => Some("ECONNABORTED"),
        Kind::BrokenPipe => Some("EPIPE"),
        Kind::TimedOut => Some("ETIMEDOUT"),
        Kind::NetworkUnreachable => Some("ENETUNREACH"),
        Kind::HostUnreachable => Some("EHOSTUNREACH"),
        Kind::NetworkDown => Some("ENETDOWN"),
        Kind::AddrNotAvailable => Some("EADDRNOTAVAIL"),
        Kind::AddrInUse => Some("EADDRINUSE"),
        _ => None,
    };
    if let Some(name) = network {
        return name.to_owned();
    }
    let reason = sb_log::node_fs::reason(error);
    reason.split(':').next().unwrap_or_default().to_owned()
}

/// What Node's error carries as `errno`: the system's number, negated.
#[cfg(not(windows))]
fn errno_number(error: &io::Error) -> Option<f64> {
    error.raw_os_error().map(|n| -f64::from(n))
}

/// What Node's error carries as `errno`: on Windows libuv's own number for the name, not
/// Winsock's (`ECONNREFUSED` is -4078 there, not -10061).
#[cfg(windows)]
fn errno_number(error: &io::Error) -> Option<f64> {
    error.raw_os_error()?;
    let number = match errno_name(error).as_str() {
        "EACCES" => -4092,
        "EADDRINUSE" => -4091,
        "EADDRNOTAVAIL" => -4090,
        "EAFNOSUPPORT" => -4089,
        "EAGAIN" => -4088,
        "ECONNABORTED" => -4079,
        "ECONNREFUSED" => -4078,
        "ECONNRESET" => -4077,
        "EHOSTUNREACH" => -4073,
        "EINVAL" => -4071,
        "EMFILE" => -4066,
        "ENETDOWN" => -4063,
        "ENETUNREACH" => -4062,
        "ENOBUFS" => -4060,
        "ENOMEM" => -4057,
        "ENOTCONN" => -4053,
        "EPERM" => -4048,
        "EPIPE" => -4047,
        "ETIMEDOUT" => -4039,
        "EOF" => -4095,
        _ => -4094,
    };
    Some(f64::from(number))
}

fn system_error(error: &io::Error, syscall: &str, message: String) -> Thrown {
    Thrown::from(ErrorInfo {
        name: "Error".to_owned(),
        message: message.into(),
        code: Some(Value::from(errno_name(error))),
        errno: errno_number(error),
        syscall: Some(syscall.into()),
        ..ErrorInfo::default()
    })
}

/// A failed read or write of an open socket.
pub(crate) fn socket_error(error: io::Error) -> Thrown {
    if let Some(tls) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
    {
        return tls_error(tls, "", &Head::default());
    }
    match error.kind() {
        io::ErrorKind::UnexpectedEof => other_side_closed(),
        _ => {
            let syscall = if error.kind() == io::ErrorKind::BrokenPipe {
                "write"
            } else {
                "read"
            };
            let message = format!("{syscall} {}", errno_name(&error));
            system_error(&error, syscall, message)
        }
    }
}

/// TLS over an open connection, checked against `host`.
pub(crate) async fn tls(
    conn: Conn,
    host: &str,
    config: Arc<rustls::ClientConfig>,
) -> Result<Conn, Thrown> {
    handshake(conn, host, config, tls_error).await
}

/// [`tls`] for an `https.request`, which words a failed handshake its own way.
pub(crate) async fn tls_of_request(
    conn: Conn,
    host: &str,
    config: Arc<rustls::ClientConfig>,
) -> Result<Conn, Thrown> {
    handshake(conn, host, config, request_error).await
}

async fn handshake(
    conn: Conn,
    host: &str,
    config: Arc<rustls::ClientConfig>,
    failed: fn(&rustls::Error, &str, &Head) -> Thrown,
) -> Result<Conn, Thrown> {
    let name = ServerName::try_from(host.to_owned())
        .map_err(|_| Thrown::coded("Error", "Invalid server name", "ERR_INVALID_ARG_VALUE"))?;
    warn_if_unchecked();
    let head = Head::default();
    let stream = TlsConnector::from(config)
        .connect(name, Sniffed::new(conn.io, head.clone()))
        .await
        .map_err(|error| {
            match error
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<rustls::Error>())
            {
                Some(tls) => failed(tls, host, &head),
                None if error.kind() != io::ErrorKind::UnexpectedEof => socket_error(error),
                None => disconnected_before_tls(),
            }
        })?;
    Ok(Conn::new(stream))
}

/// Who answers the addresses of a name.
#[derive(Clone)]
pub(crate) enum Lookup {
    System,
    /// Only the vetted addresses: a second lookup never happens.
    Pinned(PinnedLookup),
    Injected(sb_security::security::browser_security::TargetResolver),
}

fn lookup_failure(error: sb_contracts::AppError, host: &str) -> Thrown {
    let code = error.code.clone().unwrap_or_default();
    let errno = match code.as_str() {
        "ENOTFOUND" => Some(-3008.0),
        "EAI_AGAIN" => Some(-3001.0),
        "EAI_FAIL" => Some(-3004.0),
        _ => None,
    };
    let from_system = errno.is_some();
    Thrown::from(ErrorInfo {
        name: error.name,
        message: error.message.into(),
        code: error.code.map(Value::from),
        errno,
        syscall: from_system.then(|| "getaddrinfo".into()),
        hostname: from_system.then(|| host.into()),
        ..ErrorInfo::default()
    })
}

impl Lookup {
    /// The addresses of a host; an address is its own answer.
    pub(crate) async fn addresses(&self, host: &str) -> Result<Vec<IpAddr>, Thrown> {
        if ip_family(host).is_some() {
            // A scope after `%` is not part of an `IpAddr`.
            let bare = host.split('%').next().unwrap_or(host);
            return bare
                .parse()
                .map(|ip| vec![ip])
                .map_err(|_| Thrown::error(format!("Invalid IP address: {host}")));
        }
        let found: Vec<ResolvedAddress> = match self {
            Lookup::System => start(lookup_all(host.to_owned()))
                .await
                .map_err(|e| lookup_failure(e, host))?,
            Lookup::Pinned(pinned) => {
                let options = LookupOptions {
                    family: None,
                    all: true,
                };
                match pinned.lookup(host, options)? {
                    LookupAnswer::All(all) => all,
                    LookupAnswer::One(one) => vec![one],
                }
            }
            Lookup::Injected(resolve) => {
                resolve(host).await.map_err(|e| lookup_failure(e, host))?
            }
        };
        let addresses: Vec<IpAddr> = found
            .iter()
            .filter_map(|a| a.address.parse().ok())
            .collect();
        if addresses.is_empty() {
            let mut error = sb_contracts::AppError::new(format!("getaddrinfo ENOTFOUND {host}"));
            error.code = Some("ENOTFOUND".to_owned());
            return Err(lookup_failure(error, host));
        }
        Ok(addresses)
    }
}

/// How long `net` waits for one address before it tries the next.
const ATTEMPT_MS: f64 = 250.0;

async fn attempt(address: SocketAddr) -> Result<TcpStream, Thrown> {
    TcpStream::connect(address).await.map_err(|error| {
        let code = errno_name(&error);
        let at = match address.port() {
            0 => address.ip().to_string(),
            port => format!("{}:{port}", address.ip()),
        };
        system_error(&error, "connect", format!("connect {code} {at}"))
    })
}

/// A socket closed as libuv closes one on Windows: the side that sends is shut first, so what
/// was written still arrives. A socket closed with anything unread is reset there otherwise, and
/// the peer loses what it had not yet read.
#[cfg(windows)]
struct Graceful(Option<TcpStream>);

#[cfg(windows)]
impl Graceful {
    fn socket(&mut self) -> io::Result<Pin<&mut TcpStream>> {
        // Taken only as it is dropped.
        self.0
            .as_mut()
            .map(Pin::new)
            .ok_or_else(|| io::ErrorKind::NotConnected.into())
    }
}

#[cfg(windows)]
impl AsyncRead for Graceful {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        into: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.socket()?.poll_read(context, into)
    }
}

#[cfg(windows)]
impl AsyncWrite for Graceful {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.socket()?.poll_write(context, bytes)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        slices: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.socket()?.poll_write_vectored(context, slices)
    }

    fn is_write_vectored(&self) -> bool {
        self.0.as_ref().is_some_and(AsyncWrite::is_write_vectored)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.socket()?.poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.socket()?.poll_shutdown(context)
    }
}

#[cfg(windows)]
impl Drop for Graceful {
    fn drop(&mut self) {
        if let Some(Ok(socket)) = self.0.take().map(TcpStream::into_std) {
            let _ = socket.shutdown(std::net::Shutdown::Write);
        }
    }
}

/// `net.connect` over several addresses: one after another, each but the last given 250 ms.
pub(crate) async fn tcp(addresses: &[IpAddr], port: u16) -> Result<Conn, Thrown> {
    // Families alternate, beginning with the first answer's.
    let first_is_v4 = addresses.first().is_some_and(IpAddr::is_ipv4);
    let (mut leading, mut other): (Vec<IpAddr>, Vec<IpAddr>) =
        addresses.iter().partition(|a| a.is_ipv4() == first_is_v4);
    let mut order = Vec::new();
    while !leading.is_empty() || !other.is_empty() {
        order.extend((!leading.is_empty()).then(|| leading.remove(0)));
        order.extend((!other.is_empty()).then(|| other.remove(0)));
    }

    let mut failures: Vec<Thrown> = Vec::new();
    let mut remaining = order.into_iter().peekable();
    while let Some(ip) = remaining.next() {
        let connecting = attempt(SocketAddr::new(ip, port));
        let outcome = if remaining.peek().is_none() {
            connecting.await
        } else {
            let late = AbortController::new();
            let timer = {
                let late = late.clone();
                set_timeout(ATTEMPT_MS, move || late.abort(AbortReason::TimedOut))
            };
            let outcome = abortable(connecting, late.signal()).await;
            timer.clear();
            outcome.unwrap_or_else(|_| {
                Err(Thrown::coded(
                    "Error",
                    format!("connect ETIMEDOUT {ip}:{port}"),
                    "ETIMEDOUT",
                ))
            })
        };
        match outcome {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                #[cfg(windows)]
                let stream = Graceful(Some(stream));
                return Ok(Conn::new(stream));
            }
            Err(error) => failures.push(error),
        }
    }
    let mut failures = failures.into_iter();
    let first = failures
        .next()
        .unwrap_or_else(|| Thrown::error("connect failed"));
    if failures.next().is_none() {
        return Err(first);
    }
    Err(Thrown::from(ErrorInfo {
        name: "AggregateError".to_owned(),
        code: first.code().map(Value::from),
        ..ErrorInfo::default()
    }))
}

/// The status of the reply to a CONNECT; what follows the head stays in the buffer.
pub(crate) async fn connect_request(
    conn: &mut Conn,
    request: &[u8],
    dialect: Dialect,
) -> Result<f64, Thrown> {
    conn.write(request).await?;
    let head = read_head(conn, dialect).await?;
    if dialect != Dialect::Node && head.status == 100.0 {
        return Err(bad_response());
    }
    Ok(head.status)
}
