//! The proxies and origins the env-proxy cases run, each on its own thread. They accept until
//! the process ends.

#![allow(dead_code, clippy::unwrap_used)]

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub type Log<T> = Arc<Mutex<Vec<T>>>;

fn serve(listener: TcpListener, connection: impl Fn(TcpStream) + Send + Sync + 'static) -> u16 {
    let port = listener.local_addr().unwrap().port();
    let connection = Arc::new(connection);
    thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(socket) = socket else { return };
            let connection = connection.clone();
            thread::spawn(move || {
                let _ = socket.set_read_timeout(Some(Duration::from_secs(5)));
                connection(socket);
            });
        }
    });
    port
}

fn local() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").unwrap()
}

/// A request head; empty when the connection closed first.
fn head(socket: &mut TcpStream) -> String {
    let mut seen = Vec::new();
    let mut byte = [0; 1];
    while !seen.ends_with(b"\r\n\r\n") {
        match socket.read(&mut byte) {
            Ok(1) => seen.push(byte[0]),
            _ => return String::new(),
        }
    }
    String::from_utf8_lossy(&seen).into_owned()
}

fn answer(socket: &mut TcpStream, body: &str) {
    let length = body.as_bytes();
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        length.len()
    );
    let _ = socket.write_all(reply.as_bytes());
    let _ = socket.shutdown(Shutdown::Write);
}

/// Answers every request with `body`.
pub fn origin_on(listener: TcpListener, body: &'static str) -> u16 {
    serve(listener, move |mut socket| {
        if !head(&mut socket).is_empty() {
            answer(&mut socket, body);
        }
    })
}

pub fn origin(body: &'static str) -> u16 {
    origin_on(local(), body)
}

/// A proxy that answers "via-proxy" for whatever it is asked to reach; it never resolves the
/// name. The log holds `connect <authority>` or `absolute <url>`.
pub fn proxy() -> (String, Log<String>) {
    let log: Log<String> = Log::default();
    let seen = log.clone();
    let port = serve(local(), move |mut socket| {
        let request = head(&mut socket);
        let mut words = request.split(' ');
        let (Some(method), Some(target)) = (words.next(), words.next()) else {
            return;
        };
        if method != "CONNECT" {
            seen.lock().unwrap().push(format!("absolute {target}"));
            answer(&mut socket, "via-proxy");
            return;
        }
        seen.lock().unwrap().push(format!("connect {target}"));
        let _ = socket.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n");
        let mut first = [0; 4096];
        if matches!(socket.read(&mut first), Ok(n) if n > 0) {
            answer(&mut socket, "via-proxy");
        }
    });
    (format!("http://127.0.0.1:{port}"), log)
}

#[derive(Clone, Debug, Default)]
pub struct Tunnel {
    pub authority: String,
    pub proxy_authorization: Option<String>,
    /// What the client sent first inside the tunnel.
    pub first_bytes: Vec<u8>,
}

/// A proxy that logs every CONNECT and the first bytes sent through it, then hangs up.
pub fn tunnel_proxy(status: u16) -> (String, Log<Tunnel>) {
    let log: Log<Tunnel> = Log::default();
    let seen = log.clone();
    let port = serve(local(), move |mut socket| {
        let request = head(&mut socket);
        let mut lines = request.split("\r\n");
        let authority = lines.next().and_then(|l| l.split(' ').nth(1));
        let Some(authority) = authority else { return };
        let proxy_authorization = lines
            .filter_map(|line| line.split_once(": "))
            .find(|(name, _)| name.eq_ignore_ascii_case("proxy-authorization"))
            .map(|(_, value)| value.to_owned());
        let index = {
            let mut tunnels = seen.lock().unwrap();
            tunnels.push(Tunnel {
                authority: authority.to_owned(),
                proxy_authorization,
                first_bytes: Vec::new(),
            });
            tunnels.len() - 1
        };
        if status != 200 {
            let refusal = format!("HTTP/1.1 {status} Refused\r\nContent-Length: 0\r\n\r\n");
            let _ = socket.write_all(refusal.as_bytes());
            return;
        }
        let _ = socket.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n");
        let mut first = [0; 4096];
        if let Ok(n) = socket.read(&mut first) {
            seen.lock().unwrap()[index].first_bytes = first[..n].to_vec();
        }
    });
    (format!("http://127.0.0.1:{port}"), log)
}

/// An origin reached directly: it logs the first bytes, then hangs up.
pub fn silent_origin() -> (u16, Log<Vec<u8>>) {
    let log: Log<Vec<u8>> = Log::default();
    let seen = log.clone();
    let port = serve(local(), move |mut socket| {
        let mut first = [0; 4096];
        if let Ok(n) = socket.read(&mut first) {
            seen.lock().unwrap().push(first[..n].to_vec());
        }
    });
    (port, log)
}
