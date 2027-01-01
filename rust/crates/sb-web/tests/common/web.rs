//! A channel, raw WebSocket and HTTP clients, and a dashboard stand-in.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_proc::host::Host;
use sb_rt::sleep;
use sb_web::channels::web::channel::{WebChannel, WebChannelDeps, WebChannelOptions};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::TempDir;

/// The directory of the packaged portal files.
pub fn packaged_static_dir() -> String {
    format!("{}/src/channels/web/static", env!("CARGO_MANIFEST_DIR"))
}

/// The constructor's arguments, with the original's defaults.
pub struct Setup {
    pub port: f64,
    pub dashboard_port: f64,
    pub options: WebChannelOptions,
    pub env: Vec<(String, String)>,
    pub host: Option<Rc<dyn Host>>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            port: 3000.0,
            dashboard_port: 3100.0,
            options: WebChannelOptions::default(),
            env: Vec::new(),
            host: None,
        }
    }
}

impl Setup {
    /// The channel, and the temporary directory its files live in.
    pub fn build(self) -> (WebChannel, TempDir) {
        let dir = TempDir::new("strada-web");
        let mut env: sb_log::runtime_paths::Env = Default::default();
        env.insert("TMPDIR".to_owned(), dir.path());
        // Windows' `os.tmpdir()` reads TEMP, not TMPDIR.
        if cfg!(windows) {
            env.insert("TEMP".to_owned(), dir.path());
        }
        for (name, value) in self.env {
            env.insert(name, value);
        }
        let mut deps = WebChannelDeps::new(
            sb_sqlite::Db::spawn().unwrap(),
            env,
            vec![packaged_static_dir()],
            dir.join("home"),
        );
        if let Some(host) = self.host {
            deps.host = host;
        }
        let channel = WebChannel::new(self.port, self.dashboard_port, self.options, deps).unwrap();
        (channel, dir)
    }
}

/// A channel that is not connected, served by a listener of its own: what the original drives
/// with mock sockets and mock requests.
pub struct TestPortal {
    pub channel: WebChannel,
    pub port: u16,
    pub listener: sb_web::channels::web::channel::TestListener,
    pub dir: TempDir,
}

impl TestPortal {
    pub fn new(setup: Setup) -> Self {
        let (channel, dir) = setup.build();
        let listener = channel.test_listener();
        Self {
            port: listener.port(),
            listener,
            channel,
            dir,
        }
    }
}

/// Waits until `done`, letting the sockets be read. It arms no timer, so that it works under
/// virtual time too.
pub async fn until(what: &str, done: impl Fn() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "timed out waiting for {what}"
        );
        sb_rt::set_immediate().await;
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

// ─── WebSocket ───────────────────────────────────────────────────────────────

#[derive(Default)]
struct WsState {
    messages: Vec<Value>,
    close: Option<(u16, String)>,
    ended: bool,
    pings: usize,
    pongs: usize,
    silent: bool,
}

/// A raw WebSocket client that keeps every frame it received.
pub struct Ws {
    state: Rc<RefCell<WsState>>,
    writer: tokio::sync::mpsc::UnboundedSender<Option<Vec<u8>>>,
}

/// A masked client frame.
fn frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let length = payload.len();
    let mut out = vec![0x80 | opcode];
    if length < 126 {
        out.push(0x80 | length as u8);
    } else if length < 65536 {
        out.push(0xfe);
        out.extend((length as u16).to_be_bytes());
    } else {
        out.push(0xff);
        out.extend((length as u64).to_be_bytes());
    }
    let mask = [1u8, 2, 3, 4];
    out.extend(mask);
    out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i & 3]));
    out
}

/// Takes the whole frames off `buffer`; returns the replies to send.
fn consume(buffer: &mut Vec<u8>, state: &mut WsState) -> Vec<u8> {
    let mut reply = Vec::new();
    loop {
        if buffer.len() < 2 {
            return reply;
        }
        let opcode = buffer[0] & 0x0f;
        let mut length = usize::from(buffer[1] & 0x7f);
        let mut at = 2;
        if length == 126 {
            if buffer.len() < 4 {
                return reply;
            }
            length = usize::from(u16::from_be_bytes([buffer[2], buffer[3]]));
            at = 4;
        } else if length == 127 {
            if buffer.len() < 10 {
                return reply;
            }
            length = u64::from_be_bytes(buffer[2..10].try_into().unwrap()) as usize;
            at = 10;
        }
        if buffer.len() < at + length {
            return reply;
        }
        let payload: Vec<u8> = buffer[at..at + length].to_vec();
        buffer.drain(..at + length);
        match opcode {
            1 => state
                .messages
                .push(serde_json::from_slice(&payload).unwrap()),
            8 => {
                let code = payload
                    .get(..2)
                    .map_or(1005, |c| u16::from_be_bytes([c[0], c[1]]));
                let reason = String::from_utf8_lossy(payload.get(2..).unwrap_or_default());
                state.close = Some((code, reason.into_owned()));
                reply.extend(frame(8, &payload));
            }
            9 => {
                state.pings += 1;
                if !state.silent {
                    reply.extend(frame(10, &payload));
                }
            }
            10 => state.pongs += 1,
            other => panic!("unexpected opcode {other}"),
        }
    }
}

impl Ws {
    /// The handshake; `Err` is the status line of a refusal.
    pub async fn connect(port: u16, path: &str, headers: &[(&str, &str)]) -> Result<Self, String> {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut request = format!(
            "GET {path} HTTP/1.1\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
        );
        if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("host")) {
            request.push_str(&format!("Host: 127.0.0.1:{port}\r\n"));
        }
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut buffer = Vec::new();
        let mut chunk = vec![0; 65536];
        let head_end = loop {
            if let Some(end) = find(&buffer, b"\r\n\r\n") {
                break end + 4;
            }
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return Err(String::from_utf8_lossy(&buffer).into_owned()),
                Ok(n) => buffer.extend(&chunk[..n]),
            }
        };
        let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
        if !head.starts_with("HTTP/1.1 101") {
            return Err(head);
        }
        buffer.drain(..head_end);
        let state = Rc::new(RefCell::new(WsState::default()));
        let (mut read, mut write) = stream.into_split();
        let (writer, mut queue) = tokio::sync::mpsc::unbounded_channel::<Option<Vec<u8>>>();
        sb_rt::detach("ws client writes", async move {
            while let Some(Some(bytes)) = queue.recv().await {
                if write.write_all(&bytes).await.is_err() {
                    break;
                }
            }
            Ok(())
        });
        let shared = state.clone();
        let replies = writer.clone();
        sb_rt::detach("ws client reads", async move {
            loop {
                let reply = consume(&mut buffer, &mut shared.borrow_mut());
                if !reply.is_empty() {
                    let _ = replies.send(Some(reply));
                }
                match read.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => buffer.extend(&chunk[..n]),
                }
            }
            shared.borrow_mut().ended = true;
            let _ = replies.send(None);
            Ok(())
        });
        Ok(Self { state, writer })
    }

    /// A socket of `listener` that has its first frame.
    pub async fn open(port: u16) -> Self {
        let ws = Self::connect(port, "/", &[]).await.unwrap();
        ws.wait_messages(1).await;
        ws
    }

    pub fn send_bytes(&self, payload: &[u8]) {
        let _ = self.writer.send(Some(frame(1, payload)));
    }

    /// `socket.emit("message", JSON.stringify(value))`.
    pub fn send(&self, value: &Value) {
        self.send_bytes(value.to_string().as_bytes());
    }

    /// Sends, and waits until the server has read it.
    pub async fn send_and_sync(&self, value: &Value) {
        self.send(value);
        self.sync().await;
    }

    /// Waits until the server has read everything sent, and every earlier frame of its own is
    /// here.
    pub async fn sync(&self) {
        let before = self.state.borrow().pongs;
        let _ = self.writer.send(Some(frame(9, b"sync")));
        until("a pong", || self.state.borrow().pongs > before).await;
    }

    /// `getSentMessages()`.
    pub fn messages(&self) -> Vec<Value> {
        self.state.borrow().messages.clone()
    }

    /// The messages of one `type`.
    pub fn of_type(&self, kind: &str) -> Vec<Value> {
        let mut all = self.messages();
        all.retain(|m| m["type"] == kind);
        all
    }

    pub async fn wait_messages(&self, count: usize) {
        until("messages", || self.state.borrow().messages.len() >= count).await;
    }

    /// The first message of `kind`, once it is here.
    pub async fn wait_type(&self, kind: &str) -> Value {
        until(kind, || !self.of_type(kind).is_empty()).await;
        self.of_type(kind).remove(0)
    }

    /// The close frame's code and reason, once it is here.
    pub async fn wait_close(&self) -> (u16, String) {
        until("a close frame", || self.state.borrow().close.is_some()).await;
        self.state.borrow().close.clone().unwrap()
    }

    pub fn close_frame(&self) -> Option<(u16, String)> {
        self.state.borrow().close.clone()
    }

    /// The server dropped the connection.
    pub fn ended(&self) -> bool {
        self.state.borrow().ended
    }

    pub fn pings(&self) -> usize {
        self.state.borrow().pings
    }

    /// Stops answering pings.
    pub fn go_silent(&self) {
        self.state.borrow_mut().silent = true;
    }

    /// Ends the TCP connection, as a socket's `close` event follows from.
    pub fn destroy(&self) {
        let _ = self.writer.send(None);
    }
}

// ─── HTTP ────────────────────────────────────────────────────────────────────

pub struct Reply {
    pub status: u16,
    /// Names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

fn dechunk(mut rest: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(line) = find(rest, b"\r\n") {
        let size = usize::from_str_radix(std::str::from_utf8(&rest[..line]).unwrap(), 16).unwrap();
        if size == 0 {
            break;
        }
        out.extend(&rest[line + 2..line + 2 + size]);
        rest = &rest[line + 2 + size + 2..];
    }
    out
}

/// One request on its own connection.
pub async fn http(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Reply {
    let mut head = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("host")) {
        head.push_str(&format!("Host: 127.0.0.1:{port}\r\n"));
    }
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if !body.is_empty() || method != "GET" {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let (mut read, mut write) = stream.into_split();
    let mut request = head.into_bytes();
    request.extend_from_slice(body);
    // A refusal may arrive while the body is still being written.
    sb_rt::detach("request", async move {
        let _ = write.write_all(&request).await;
        // The write side stays open until the server has answered.
        sleep(60_000.0).await;
        drop(write);
        Ok(())
    });
    let mut data = Vec::new();
    let mut chunk = vec![0; 65536];
    loop {
        match read.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => data.extend(&chunk[..n]),
        }
    }
    let end = find(&data, b"\r\n\r\n").expect("a response head");
    let head = String::from_utf8_lossy(&data[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let mut body = data[end + 4..].to_vec();
    if headers
        .iter()
        .any(|(n, v)| n == "transfer-encoding" && v == "chunked")
    {
        body = dechunk(&body);
    }
    Reply {
        status,
        headers,
        body,
    }
}

pub async fn get(port: u16, path: &str, headers: &[(&str, &str)]) -> Reply {
    http(port, "GET", path, headers, b"").await
}

// ─── the dashboard ───────────────────────────────────────────────────────────

/// What the stand-in received.
#[derive(Clone, Debug)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    /// Names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Recorded {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Status, `Content-Type` and body.
pub type Answer = (u16, String, Vec<u8>);

/// Where the channel's proxied requests go (the original stubs `fetch`).
pub struct Dashboard {
    port: u16,
    requests: Rc<RefCell<Vec<Recorded>>>,
}

impl Dashboard {
    pub async fn start(answer: impl Fn(&Recorded) -> Answer + 'static) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests: Rc<RefCell<Vec<Recorded>>> = Rc::default();
        let seen = requests.clone();
        let answer = Rc::new(answer);
        let open = Rc::new(Cell::new(0));
        sb_rt::detach("dashboard", async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (seen, answer) = (seen.clone(), answer.clone());
                open.set(open.get() + 1);
                sb_rt::detach("dashboard connection", async move {
                    let mut data = Vec::new();
                    let mut chunk = vec![0; 65536];
                    loop {
                        if let Some(end) = find(&data, b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&data[..end]).into_owned();
                            let mut lines = head.split("\r\n");
                            let mut first = lines.next().unwrap().split(' ');
                            let (method, path) = (first.next().unwrap(), first.next().unwrap());
                            let headers: Vec<(String, String)> = lines
                                .filter_map(|l| l.split_once(':'))
                                .map(|(n, v)| (n.to_ascii_lowercase(), v.trim().to_owned()))
                                .collect();
                            let length: usize = headers
                                .iter()
                                .find(|(n, _)| n == "content-length")
                                .map_or(0, |(_, v)| v.parse().unwrap());
                            if data.len() >= end + 4 + length {
                                let request = Recorded {
                                    method: method.to_owned(),
                                    path: path.to_owned(),
                                    headers,
                                    body: data[end + 4..end + 4 + length].to_vec(),
                                };
                                let (status, kind, body) = answer(&request);
                                seen.borrow_mut().push(request);
                                let mut out = format!(
                                    "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\n\
                                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                )
                                .into_bytes();
                                out.extend(body);
                                let _ = stream.write_all(&out).await;
                                break;
                            }
                        }
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => data.extend(&chunk[..n]),
                        }
                    }
                    Ok(())
                });
            }
            Ok(())
        });
        Self { port, requests }
    }

    /// Answers every request `200 {}` as JSON.
    pub async fn ok() -> Self {
        Self::start(|_| (200, "application/json".to_owned(), b"{}".to_vec())).await
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.requests.borrow().clone()
    }

    pub fn clear(&self) {
        self.requests.borrow_mut().clear();
    }
}

// ─── sessions ────────────────────────────────────────────────────────────────

/// A socket and the `connected` frame its `session_init` was answered with.
pub struct Session {
    pub ws: Ws,
    pub connected: Value,
    pub chat_id: String,
    pub reconnect_token: String,
}

/// The `connected` frames so far.
fn connected_count(ws: &Ws) -> usize {
    ws.of_type("connected").len()
}

/// Sends a `session_init` or `reconnect` frame on `ws` and waits for its answer.
pub async fn handshake(ws: &Ws, init: &Value) -> Value {
    let before = connected_count(ws);
    ws.send(init);
    until("the session", || connected_count(ws) > before).await;
    // What is replayed follows the answer in the same turn.
    ws.sync().await;
    ws.of_type("connected").remove(before)
}

/// A new socket after its `session_init`.
pub async fn session_with(port: u16, init: &Value) -> Session {
    let ws = Ws::open(port).await;
    let connected = handshake(&ws, init).await;
    let text = |key: &str| connected[key].as_str().unwrap_or_default().to_owned();
    Session {
        chat_id: text("chatId"),
        reconnect_token: text("reconnectToken"),
        connected,
        ws,
    }
}

/// A socket whose `session_init` claims `profile_id`, with the token that proves it.
pub async fn connect_profile(channel: &WebChannel, port: u16, profile_id: Option<&str>) -> Session {
    let mut init = serde_json::json!({ "type": "session_init" });
    if let Some(id) = profile_id {
        let identity = channel.test_identity_store().issue(Some(id)).unwrap();
        init["profileId"] = identity.profile_id.into();
        init["profileToken"] = identity.profile_token.into();
    }
    session_with(port, &init).await
}

/// Ends the socket and waits until the channel has seen it.
pub async fn close_socket(channel: &WebChannel, ws: &Ws, chat_id: &str) {
    ws.destroy();
    until("the disconnect", || !channel.test_has_client(chat_id)).await;
}
