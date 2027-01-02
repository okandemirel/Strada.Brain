//! A TCP connection as Node makes one to a name: its addresses in Node's order, each failure in
//! Node's words.

use std::collections::VecDeque;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};

use sb_rt::{AbortController, AbortReason, abortable, set_timeout};
use tokio::net::TcpStream;

/// `autoSelectFamilyAttemptTimeout`: how long an address that has a successor is waited for.
const ATTEMPT_MS: f64 = 250.0;

/// Whether an error of this kind is one a connection attempt fails with.
pub(super) fn is_connect_failure(kind: ErrorKind) -> bool {
    code(kind).is_some()
}

fn code(kind: ErrorKind) -> Option<&'static str> {
    Some(match kind {
        ErrorKind::ConnectionRefused => "ECONNREFUSED",
        ErrorKind::ConnectionReset => "ECONNRESET",
        ErrorKind::NetworkUnreachable => "ENETUNREACH",
        ErrorKind::HostUnreachable => "EHOSTUNREACH",
        ErrorKind::TimedOut => "ETIMEDOUT",
        ErrorKind::AddrNotAvailable => "EADDRNOTAVAIL",
        ErrorKind::PermissionDenied => "EACCES",
        _ => return None,
    })
}

fn worded(kind: ErrorKind, address: IpAddr, port: u16) -> String {
    let named = format!(
        "connect {} {address}:{port}",
        code(kind).unwrap_or("ECONNREFUSED")
    );
    // Where `connect` fails at once, Node also names the socket's own end.
    match kind {
        ErrorKind::NetworkUnreachable | ErrorKind::AddrNotAvailable => {
            let local = if address.is_ipv4() { "0.0.0.0" } else { "::" };
            format!("{named} - Local ({local}:0)")
        }
        _ => named,
    }
}

/// The order Node tries the addresses of a name in: each once, the families in turns, beginning
/// with that of the first.
fn in_node_s_order(mut found: Vec<IpAddr>) -> Vec<IpAddr> {
    let mut seen = Vec::new();
    found.retain(|address| {
        let new = !seen.contains(address);
        seen.push(*address);
        new
    });
    let Some(first) = found.first().copied() else {
        return found;
    };
    let (mut same, mut other): (VecDeque<IpAddr>, VecDeque<IpAddr>) = found
        .into_iter()
        .partition(|address| address.is_ipv4() == first.is_ipv4());
    let mut ordered = Vec::new();
    while !same.is_empty() || !other.is_empty() {
        ordered.extend(same.pop_front());
        ordered.extend(other.pop_front());
    }
    ordered
}

/// The addresses of a name; a literal is its own.
pub(super) async fn lookup(host: &str, port: u16) -> Option<Vec<IpAddr>> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(found) = test_hooks::named(host) {
        return Some(found);
    }
    if let Ok(address) = host.parse() {
        return Some(vec![address]);
    }
    let found = tokio::net::lookup_host((host, port)).await.ok()?;
    Some(found.map(|address| address.ip()).collect())
}

#[cfg(any(test, feature = "test-hooks"))]
pub mod test_hooks {
    use std::cell::RefCell;
    use std::net::IpAddr;

    thread_local! {
        static NAMES: RefCell<Vec<(String, Vec<IpAddr>)>> = const { RefCell::new(Vec::new()) };
    }

    /// What `host` resolves to for the Socket Mode socket of this thread.
    pub fn resolve(host: &str, addresses: Vec<IpAddr>) {
        NAMES.with_borrow_mut(|names| names.push((host.to_owned(), addresses)));
    }

    pub(super) fn named(host: &str) -> Option<Vec<IpAddr>> {
        NAMES.with_borrow(|names| {
            let found = names.iter().find(|(name, _)| name == host);
            found.map(|(_, addresses)| addresses.clone())
        })
    }
}

/// The first address that takes a connection, or what each of them failed with. `limit` bounds
/// the wait for the last one too.
pub(super) async fn connect(
    found: Vec<IpAddr>,
    port: u16,
    limit: Option<f64>,
) -> Result<TcpStream, Vec<String>> {
    let ordered = in_node_s_order(found);
    let mut failed = Vec::new();
    for (at, address) in ordered.iter().copied().enumerate() {
        let wait = if at + 1 < ordered.len() {
            Some(ATTEMPT_MS)
        } else {
            limit
        };
        let deadline = AbortController::new();
        let timer = wait.map(|ms| {
            let deadline = deadline.clone();
            set_timeout(ms, move || deadline.abort(AbortReason::TimedOut))
        });
        let tried = abortable(
            TcpStream::connect(SocketAddr::new(address, port)),
            deadline.signal(),
        )
        .await;
        if let Some(timer) = timer {
            timer.clear();
        }
        match tried {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(error)) => failed.push(worded(error.kind(), address, port)),
            Err(_) => failed.push(worded(ErrorKind::TimedOut, address, port)),
        }
    }
    Err(failed)
}
