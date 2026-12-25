//! Raw servers on 127.0.0.1, on a thread of their own, that keep what they are sent: the same
//! ones `rust/fixtures/sb-net/record-wire.ts` records against.

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sb_rt::{run, sleep, start};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

type Leaf = (CertificateDer<'static>, Vec<u8>);

/// A root made for the run, and the two certificates it signs.
pub struct Certificates {
    pub root: CertificateDer<'static>,
    /// For `sink.test` and its neighbours.
    pub sink: Leaf,
    /// For `wrong.test`.
    pub wrong: Leaf,
}

impl Certificates {
    pub fn new() -> Self {
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "sink root");
        let key = rcgen::KeyPair::generate().unwrap();
        let root = params.self_signed(&key).unwrap().der().clone();
        let issuer = rcgen::Issuer::new(params, key);
        let leaf = |names: &[&str]| {
            let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
            let mut params = rcgen::CertificateParams::new(names).unwrap();
            params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
            let key = rcgen::KeyPair::generate().unwrap();
            let cert = params.signed_by(&key, &issuer).unwrap().der().clone();
            (cert, key.serialize_der())
        };
        Self {
            root,
            sink: leaf(&["sink.test", "other.test", "secure-proxy.test", "127.0.0.1"]),
            wrong: leaf(&["wrong.test"]),
        }
    }
}

pub struct Reply {
    /// `None` sends nothing.
    pub send: Option<Vec<u8>>,
    pub close: bool,
}

pub struct Server {
    /// `http`, `https`, `wrong-name`, `connect` or `socks`.
    pub kind: String,
    pub secure: bool,
    pub replies: Vec<Reply>,
}

/// Server name, connection number, bytes.
type Seen = Arc<Mutex<Vec<(String, u32, Vec<u8>)>>>;

pub struct Servers {
    seen: Seen,
    ports: Vec<(String, u16)>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

struct Shared {
    name: String,
    server: Server,
    served: Cell<usize>,
    seen: Seen,
    ports: Vec<(String, u16)>,
}

impl Shared {
    fn note(&self, connection: u32, bytes: &[u8]) {
        let entry = (self.name.clone(), connection, bytes.to_vec());
        self.seen.lock().unwrap().push(entry);
    }

    fn reply(&self, at: usize) -> Option<&[u8]> {
        self.server.replies.get(at)?.send.as_deref()
    }
}

/// Where a request with a `Content-Length`, or none, ends.
fn whole_request(buffer: &[u8]) -> Option<usize> {
    let head = buffer.windows(4).position(|w| w == b"\r\n\r\n")?;
    let text = String::from_utf8_lossy(&buffer[..head]).to_ascii_lowercase();
    let length = text
        .split("\r\n")
        .skip(1)
        .find_map(|line| line.strip_prefix("content-length:"))
        .and_then(|value| value.trim_start_matches(' ').parse::<usize>().ok())
        .unwrap_or(0);
    let end = head + 4 + length;
    (buffer.len() >= end).then_some(end)
}

async fn more<S: AsyncRead + Unpin>(io: &mut S, buffer: &mut Vec<u8>) -> bool {
    let mut chunk = [0; 4096];
    match io.read(&mut chunk).await {
        Ok(0) | Err(_) => false,
        Ok(n) => {
            buffer.extend_from_slice(&chunk[..n]);
            true
        }
    }
}

async fn send<S: AsyncWrite + Unpin>(io: &mut S, bytes: &[u8]) {
    // A client that has hung up is the case's business.
    let _ = io.write_all(bytes).await;
    let _ = io.flush().await;
}

async fn pipe<S: AsyncRead + AsyncWrite + Unpin>(
    mut io: S,
    port: u16,
    greeting: &[u8],
    early: &[u8],
) {
    let Ok(mut upstream) = TcpStream::connect(("127.0.0.1", port)).await else {
        return;
    };
    send(&mut io, greeting).await;
    send(&mut upstream, early).await;
    let _ = copy_bidirectional(&mut io, &mut upstream).await;
}

async fn socks<S: AsyncRead + AsyncWrite + Unpin>(shared: Rc<Shared>, mut io: S, connection: u32) {
    let mut buffer = Vec::new();
    macro_rules! wait_for {
        ($length:expr) => {
            while buffer.len() < $length {
                if !more(&mut io, &mut buffer).await {
                    return;
                }
            }
        };
    }
    wait_for!(2);
    let greeting = 2 + usize::from(buffer[1]);
    wait_for!(greeting);
    shared.note(connection, &buffer[..greeting]);
    let password = buffer[2..greeting].contains(&2);
    buffer.drain(..greeting);
    if let Some(reply) = shared.reply(0) {
        send(&mut io, reply).await;
        more(&mut io, &mut buffer).await;
        return;
    }
    send(&mut io, &[5, if password { 2 } else { 0 }]).await;
    if password {
        wait_for!(2);
        let user = usize::from(buffer[1]);
        wait_for!(3 + user);
        let end = 3 + user + usize::from(buffer[2 + user]);
        wait_for!(end);
        shared.note(connection, &buffer[..end]);
        buffer.drain(..end);
        send(&mut io, shared.reply(1).unwrap_or(&[1, 0])).await;
    }
    wait_for!(5);
    let size = match buffer[3] {
        1 => 10,
        4 => 22,
        _ => 7 + usize::from(buffer[4]),
    };
    wait_for!(size);
    let port = u16::from_be_bytes([buffer[size - 2], buffer[size - 1]]);
    let to = shared
        .ports
        .iter()
        .find(|(_, p)| *p == port)
        .map_or_else(|| port.to_string(), |(n, _)| n.clone());
    let mut noted = buffer[..size - 2].to_vec();
    noted.extend_from_slice(format!("{{{to}}}").as_bytes());
    shared.note(connection, &noted);
    buffer.drain(..size);
    if let Some(reply) = shared.reply(2) {
        send(&mut io, reply).await;
        more(&mut io, &mut buffer).await;
        return;
    }
    pipe(io, port, &[5, 0, 0, 1, 127, 0, 0, 1, 0, 0], &buffer).await;
}

async fn serve<S: AsyncRead + AsyncWrite + Unpin>(shared: Rc<Shared>, mut io: S, connection: u32) {
    let mut buffer = Vec::new();
    loop {
        let Some(end) = whole_request(&buffer) else {
            if !more(&mut io, &mut buffer).await {
                // A request cut short by the client is noted as far as it came.
                if !buffer.is_empty() {
                    shared.note(connection, &buffer);
                }
                return;
            }
            continue;
        };
        let request: Vec<u8> = buffer.drain(..end).collect();
        shared.note(connection, &request);
        let line = String::from_utf8_lossy(&request);
        let line = line.split("\r\n").next().unwrap_or_default();
        let at = shared.served.get();
        shared.served.set(at + 1);
        let reply = shared.server.replies.get(at);
        if shared.server.kind == "connect"
            && line.starts_with("CONNECT ")
            && shared.reply(at).is_none()
        {
            let port = line
                .split(' ')
                .nth(1)
                .and_then(|to| to.rsplit(':').next())
                .and_then(|port| port.parse().ok())
                .unwrap_or(0);
            let greeting = b"HTTP/1.1 200 Connection established\r\n\r\n";
            pipe(io, port, greeting, &buffer).await;
            return;
        }
        let Some(reply) = reply else { return };
        if let Some(bytes) = &reply.send {
            send(&mut io, bytes).await;
        }
        if reply.close {
            let _ = io.shutdown().await;
            // Whatever else the client says is read and dropped.
            while more(&mut io, &mut buffer).await {}
            return;
        }
    }
}

fn acceptor(leaf: &Leaf) -> TlsAcceptor {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf.1.clone()));
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![leaf.0.clone()], key)
        .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    TlsAcceptor::from(Arc::new(config))
}

async fn listen(shared: Rc<Shared>, listener: TcpListener, tls: Option<TlsAcceptor>) {
    let mut connections = 0;
    while let Ok((socket, _)) = listener.accept().await {
        connections += 1;
        let (shared, tls, connection) = (shared.clone(), tls.clone(), connections);
        start(async move {
            let socks_server = shared.server.kind == "socks";
            match tls {
                Some(tls) => {
                    if let Ok(io) = tls.accept(socket).await {
                        serve(shared, io, connection).await;
                    }
                }
                None if socks_server => socks(shared, socket, connection).await,
                None => serve(shared, socket, connection).await,
            }
        });
    }
}

impl Servers {
    pub fn start(certificates: &Certificates, servers: Vec<(String, Server)>) -> Self {
        let seen: Seen = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, listening) = mpsc::channel();
        let (sink, wrong) = (certificates.sink.clone(), certificates.wrong.clone());
        let (noted, stopping) = (seen.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            run(async move {
                let mut bound = Vec::new();
                for (name, server) in servers {
                    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
                    bound.push((name, server, listener));
                }
                let ports: Vec<(String, u16)> = bound
                    .iter()
                    .map(|(n, _, l)| (n.clone(), l.local_addr().unwrap().port()))
                    .collect();
                for (name, server, listener) in bound {
                    let tls = match server.kind.as_str() {
                        "https" => Some(acceptor(&sink)),
                        "wrong-name" => Some(acceptor(&wrong)),
                        _ => server.secure.then(|| acceptor(&sink)),
                    };
                    // A location may name a port only the run knows.
                    let mut server = server;
                    for reply in &mut server.replies {
                        if let Some(bytes) = &mut reply.send {
                            for (name, port) in &ports {
                                let from = format!("{{{name}}}").into_bytes();
                                while let Some(at) =
                                    bytes.windows(from.len()).position(|w| w == from)
                                {
                                    bytes.splice(at..at + from.len(), port.to_string().bytes());
                                }
                            }
                        }
                    }
                    let shared = Rc::new(Shared {
                        name,
                        server,
                        served: Cell::new(0),
                        seen: noted.clone(),
                        ports: ports.clone(),
                    });
                    start(listen(shared, listener, tls));
                }
                ready.send(ports).unwrap();
                while !stopping.load(Ordering::Relaxed) {
                    sleep(2.0).await;
                }
            })
            .unwrap();
        });
        let ports = listening.recv().unwrap();
        Self {
            seen,
            ports,
            stop,
            thread: Some(thread),
        }
    }

    pub fn ports(&self) -> Vec<(String, u16)> {
        self.ports.clone()
    }

    pub fn port(&self, name: &str) -> u16 {
        self.ports.iter().find(|(n, _)| n == name).unwrap().1
    }

    /// What was sent so far, after a moment for bytes still on their way.
    pub fn stop(mut self) -> Vec<(String, u32, Vec<u8>)> {
        std::thread::sleep(std::time::Duration::from_millis(15));
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
        std::mem::take(&mut *self.seen.lock().unwrap())
    }
}
