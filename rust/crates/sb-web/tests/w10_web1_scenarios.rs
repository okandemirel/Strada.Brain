//! The scenarios `fixtures/sb-web/W10-WEB1/record.ts` recorded from the original, run on the
//! port: the same raw clients, the same stand-ins, the same masking.

// Test code may unwrap.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver,
    IChannelRichMessaging, IChannelSender, IChannelStreaming, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType, ResponseAttribution, ResponseFeedbackPort,
};
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::logger::{create_logger, get_log_ring_buffer};
use sb_proc::host::{Child, ChildEvent, ExitStatus, Host, Listener, ProcError, SpawnSpec};
use sb_replay::Outcome;
use sb_rt::{set_timeout, sleep};
use sb_web::channels::web::channel::{WebChannel, WebChannelDeps, WebChannelOptions};
use sha2::Digest;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const SETTLE: f64 = 120.0;

type Events = Rc<RefCell<Vec<Value>>>;

fn object<const N: usize>(members: [(&str, Value); N]) -> Value {
    let mut out = Object::new();
    for (key, value) in members {
        out.insert(key, value);
    }
    Value::Object(out)
}

fn text(value: &str) -> Value {
    Value::from(value)
}

fn lossy(value: &Value) -> String {
    match value {
        Value::String(s) => s.to_string_lossy().to_string(),
        other => json::stringify(other).unwrap(),
    }
}

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key)
}

fn string(value: &Value, key: &str) -> Option<String> {
    get(value, key).map(lossy)
}

/// `latin1` of the bytes.
fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|b| char::from(*b)).collect()
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

// ─── raw clients ─────────────────────────────────────────────────────────────

#[derive(Default)]
struct Received {
    buffer: Vec<u8>,
    got: Vec<String>,
    upgraded: bool,
    destroyed: bool,
}

impl Received {
    /// Cuts what arrived into the head and the frames; returns the replies to send.
    fn parse(&mut self) -> Vec<u8> {
        let mut reply = Vec::new();
        if !self.upgraded {
            let Some(end) = find(&self.buffer, b"\r\n\r\n") else {
                return reply;
            };
            let head = latin1(&self.buffer[..end + 4]);
            self.buffer.drain(..end + 4);
            let switched = head.starts_with("HTTP/1.1 101");
            self.got.push(format!("head:{head}"));
            if !switched {
                return reply;
            }
            self.upgraded = true;
        }
        loop {
            if self.buffer.len() < 2 {
                return reply;
            }
            let opcode = self.buffer[0] & 0x0f;
            let mut length = usize::from(self.buffer[1] & 0x7f);
            let mut at = 2;
            if length == 126 {
                if self.buffer.len() < 4 {
                    return reply;
                }
                length = usize::from(u16::from_be_bytes([self.buffer[2], self.buffer[3]]));
                at = 4;
            } else if length == 127 {
                if self.buffer.len() < 10 {
                    return reply;
                }
                length = u64::from_be_bytes(self.buffer[2..10].try_into().unwrap()) as usize;
                at = 10;
            }
            if self.buffer.len() < at + length {
                return reply;
            }
            let payload: Vec<u8> = self.buffer[at..at + length].to_vec();
            self.buffer.drain(..at + length);
            match opcode {
                1 => self
                    .got
                    .push(format!("text:{}", String::from_utf8_lossy(&payload))),
                8 => {
                    let code = if payload.len() >= 2 {
                        u16::from_be_bytes([payload[0], payload[1]]).to_string()
                    } else {
                        String::new()
                    };
                    let rest = payload.get(2..).unwrap_or_default();
                    self.got
                        .push(format!("close:{code}:{}", String::from_utf8_lossy(rest)));
                    reply.extend(frame(8, &payload, true));
                }
                9 => self.got.push("ping".to_owned()),
                other => self.got.push(format!(
                    "op{other}:{}",
                    payload
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>()
                )),
            }
        }
    }
}

struct Client {
    received: Rc<RefCell<Received>>,
    writer: tokio::sync::mpsc::UnboundedSender<Option<Vec<u8>>>,
}

impl Client {
    async fn open(port: u16) -> Self {
        let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let (mut read, mut write) = stream.into_split();
        let received = Rc::new(RefCell::new(Received::default()));
        let (writer, mut queue) = tokio::sync::mpsc::unbounded_channel::<Option<Vec<u8>>>();
        let replies = writer.clone();
        sb_rt::detach("client writes", async move {
            while let Some(Some(bytes)) = queue.recv().await {
                if write.write_all(&bytes).await.is_err() {
                    break;
                }
            }
            drop(write);
            Ok(())
        });
        let shared = received.clone();
        sb_rt::detach("client reads", async move {
            let mut chunk = vec![0; 65536];
            loop {
                match read.read(&mut chunk).await {
                    Ok(0) => {
                        let mut received = shared.borrow_mut();
                        if !received.destroyed {
                            received.got.push("eof".to_owned());
                        }
                        // A Node socket ends its own side when the other one has.
                        let _ = replies.send(None);
                        break;
                    }
                    Ok(n) => {
                        let mut received = shared.borrow_mut();
                        received.buffer.extend(&chunk[..n]);
                        let reply = received.parse();
                        if !reply.is_empty() {
                            let _ = replies.send(Some(reply));
                        }
                    }
                    Err(_) => {
                        shared.borrow_mut().got.push("error".to_owned());
                        break;
                    }
                }
            }
            Ok(())
        });
        Self { received, writer }
    }

    fn write(&self, bytes: Vec<u8>) {
        let _ = self.writer.send(Some(bytes));
    }

    /// `socket.destroy()`.
    fn destroy(&self) {
        self.received.borrow_mut().destroyed = true;
        let _ = self.writer.send(None);
    }
}

/// A masked client frame.
fn frame(opcode: u8, payload: &[u8], fin: bool) -> Vec<u8> {
    let length = payload.len();
    let first = if fin { 0x80 | opcode } else { opcode };
    let mut out = vec![first];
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

/// A large body stands as its digest.
fn short(bytes: &[u8]) -> String {
    if bytes.len() > 4000 {
        let digest: String = sha2::Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("sha256:{digest} {}", bytes.len())
    } else {
        latin1(bytes)
    }
}

/// One HTTP exchange: everything the server sends until it closes.
async fn exchange(port: u16, request: Vec<u8>) -> Value {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stream.write_all(&request).await.unwrap();
    let data = Rc::new(RefCell::new(Vec::new()));
    let read = {
        let data = data.clone();
        sb_rt::start(async move {
            let mut chunk = vec![0; 65536];
            loop {
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => data.borrow_mut().extend(&chunk[..n]),
                }
            }
        })
    };
    sb_rt::race(vec![read, sb_rt::start(sleep(3000.0))]).await;
    let data = data.borrow().clone();
    let Some(end) = find(&data, b"\r\n\r\n") else {
        return object([("head", text(&latin1(&data)))]);
    };
    let head = latin1(&data[..end + 4]);
    let mut rest = data[end + 4..].to_vec();
    if !head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        return object([("head", text(&head)), ("body", text(&short(&rest)))]);
    }
    let mut chunks = Vec::new();
    while let Some(line) = find(&rest, b"\r\n") {
        let size = usize::from_str_radix(std::str::from_utf8(&rest[..line]).unwrap(), 16).unwrap();
        if size == 0 {
            break;
        }
        chunks.push(text(&short(&rest[line + 2..line + 2 + size])));
        rest.drain(..line + 2 + size + 2);
    }
    object([
        ("head", text(&head)),
        ("chunks", Value::Array(chunks)),
        ("tail", text(&latin1(&rest))),
    ])
}

/// Bytes as they are, in `parts` a moment apart, then a half close when `end` is set.
async fn raw_exchange(port: u16, parts: Vec<Vec<u8>>, end: bool, hold: f64) -> Value {
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let (mut read_half, mut write_half) = stream.into_split();
    let data = Rc::new(RefCell::new(Vec::new()));
    let read = {
        let data = data.clone();
        sb_rt::start(async move {
            let mut chunk = vec![0; 65536];
            loop {
                match read_half.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => data.borrow_mut().extend(&chunk[..n]),
                }
            }
        })
    };
    // Kept until the end: dropping the writing half closes it.
    let writing = sb_rt::start(async move {
        for (index, part) in parts.into_iter().enumerate() {
            if index > 0 {
                sleep(40.0).await;
            }
            let _ = write_half.write_all(&part).await;
        }
        if end {
            let _ = write_half.shutdown().await;
        }
        Rc::new(write_half)
    });
    let closed = sb_rt::race(vec![read, sb_rt::start(sleep(hold))])
        .await
        .index
        == 0;
    let data = data.borrow().clone();
    drop(writing);
    object([
        ("raw", text(&runs(&latin1(&data)))),
        ("closed", Value::Bool(closed)),
    ])
}

/// A long run of one letter stands as its length.
fn runs(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    chars
        .chunk_by(|a, b| a == b)
        .map(|run| match run {
            [char, ..] if run.len() >= 100 && char.is_ascii_lowercase() => {
                format!("<{char} x {}>", run.len())
            }
            _ => run.iter().collect(),
        })
        .collect()
}

/// `Buffer.from(text, "latin1")`.
fn latin1_bytes(text: &str) -> Vec<u8> {
    text.chars().map(|c| c as u32 as u8).collect()
}

// ─── stand-ins ───────────────────────────────────────────────────────────────

struct Feedback(Events);

impl ResponseFeedbackPort for Feedback {
    fn record_response(&self, chat_id: &str, message_ref: &str, attribution: ResponseAttribution) {
        self.0.borrow_mut().push(object([
            ("recordResponse", text(chat_id)),
            ("messageRef", text(message_ref)),
            ("attribution", describe::attribution(&attribution)),
        ]));
    }
    fn react(
        &self,
        r#type: ReactionType,
        target: ReactionTarget,
        user_id: Option<&str>,
        source: ReactionSource,
    ) -> bool {
        let mut members = Object::new();
        members.insert("react", describe::reaction(r#type));
        members.insert("target", describe::target(&target));
        if let Some(user) = user_id {
            members.insert("userId", text(user));
        }
        members.insert("source", describe::source(source));
        self.0.borrow_mut().push(Value::Object(members));
        true
    }
}

mod describe {
    include!("w10_web1_support/describe.rs");
}

struct Npm {
    mode: String,
    events: Events,
}

struct NpmChild {
    events: Events,
}

impl Child for NpmChild {
    fn pid(&self) -> Option<i32> {
        Some(1)
    }
    fn kill(&self, signal: &str) -> bool {
        self.events
            .borrow_mut()
            .push(object([("kill", text(signal))]));
        true
    }
}

impl Host for Npm {
    fn platform(&self) -> String {
        "linux".to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn exec_path(&self) -> String {
        String::new()
    }
    fn exists(&self, _: &str) -> bool {
        false
    }
    fn now(&self) -> f64 {
        sb_rt::date_now()
    }
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        let mut env: Vec<String> = spec
            .env
            .iter()
            .flatten()
            .map(|(name, _)| name.clone())
            .collect();
        env.sort();
        // On Windows `npm` is a `.cmd` file run through the shell: the line is read back, so the
        // one recording serves both.
        let (file, started) = if cfg!(windows) && spec.file.ends_with("cmd.exe") {
            let script = spec.args[3]
                .strip_prefix("\"npm.cmd run ")
                .and_then(|line| line.strip_suffix('"'))
                .unwrap();
            assert_eq!(spec.args[..3], ["/d", "/s", "/c"]);
            ("npm".to_owned(), vec!["run".to_owned(), script.to_owned()])
        } else {
            (spec.file.clone(), spec.args.clone())
        };
        self.events.borrow_mut().push(object([
            ("spawn", text(&file)),
            (
                "args",
                Value::Array(started.iter().map(|a| text(a)).collect()),
            ),
            ("cwd", text(spec.cwd.as_deref().unwrap_or_default())),
            ("env", Value::Array(env.iter().map(|a| text(a)).collect())),
        ]));
        let mode = self.mode.clone();
        let test = started.get(1).is_some_and(|a| a == "test");
        let args = started.join(" ");
        set_timeout(400.0, move || {
            let close = |code: Option<i64>, signal: Option<&str>| {
                listener(ChildEvent::Close(ExitStatus {
                    code,
                    signal: signal.map(str::to_owned),
                }));
            };
            match mode.as_str() {
                "error" => {
                    listener(ChildEvent::Error(ProcError::System {
                        message: "spawn npm ENOENT".to_owned(),
                        code: "ENOENT".to_owned(),
                    }));
                    close(Some(-2), None);
                }
                "signal" => close(None, Some("SIGTERM")),
                "killed" => close(None, Some("SIGKILL")),
                "long" => {
                    let lines: String = (0..30).map(|i| format!("line {i}\r\n")).collect();
                    listener(ChildEvent::Stdout(
                        format!("{lines}{}", "é".repeat(40000)).into_bytes(),
                    ));
                    listener(ChildEvent::Stdout(b"never kept".to_vec()));
                    listener(ChildEvent::Stderr("x".repeat(5000).into_bytes()));
                    close(Some(1), None);
                }
                "silent" => close(Some(0), None),
                _ if test => {
                    listener(ChildEvent::Stderr(b"failing line\n".to_vec()));
                    close(Some(3), None);
                }
                _ => {
                    listener(ChildEvent::Stdout(
                        format!("fake npm {args}\nbuilt\n").into_bytes(),
                    ));
                    close(Some(0), None);
                }
            }
        });
        Ok(Rc::new(NpmChild {
            events: self.events.clone(),
        }))
    }
    fn kill(&self, _: f64, _: &str) -> bool {
        false
    }
}

// ─── the dashboard the proxy forwards to ─────────────────────────────────────

async fn dashboard(events: Events, replies: Value) -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    sb_rt::detach("dashboard", async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let events = events.clone();
            let replies = replies.clone();
            sb_rt::detach("dashboard request", async move {
                let mut data = Vec::new();
                let mut chunk = vec![0; 65536];
                loop {
                    let Ok(n) = socket.read(&mut chunk).await else {
                        return Ok(());
                    };
                    if n == 0 {
                        return Ok(());
                    }
                    data.extend(&chunk[..n]);
                    let Some(end) = find(&data, b"\r\n\r\n") else {
                        continue;
                    };
                    let head = latin1(&data[..end]);
                    let mut lines = head.split("\r\n");
                    let line = lines.next().unwrap_or_default().to_owned();
                    let length: usize = head
                        .to_ascii_lowercase()
                        .split("\r\n")
                        .find_map(|h| h.strip_prefix("content-length: ").map(str::to_owned))
                        .map_or(0, |v| v.parse().unwrap());
                    if data.len() < end + 4 + length {
                        continue;
                    }
                    let mut kept: Vec<String> = lines
                        .filter(|h| {
                            let h = h.to_ascii_lowercase();
                            [
                                "authorization",
                                "origin",
                                "referer",
                                "x-strada",
                                "content-type",
                                "content-length",
                                "cache-control",
                                "pragma",
                                "accept:",
                            ]
                            .iter()
                            .any(|p| h.starts_with(p))
                        })
                        .map(str::to_owned)
                        .collect();
                    kept.sort();
                    let body = latin1(&data[end + 4..]);
                    let body = if body.len() > 200 {
                        format!("{} bytes", data.len() - end - 4)
                    } else {
                        body
                    };
                    events.borrow_mut().push(object([
                        ("dashboard", text(&line)),
                        (
                            "headers",
                            Value::Array(kept.iter().map(|h| text(h)).collect()),
                        ),
                        ("body", text(&body)),
                    ]));
                    if let Some((_, name)) = line.split_once("reply=") {
                        let name: String = name
                            .chars()
                            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                            .collect();
                        let canned = string(&replies, &name).unwrap();
                        if canned == "hang" {
                            // Until the other side gives up.
                            while !matches!(socket.read(&mut chunk).await, Ok(0) | Err(_)) {}
                            return Ok(());
                        }
                        let vars = HashMap::from([("dashboardPort".to_owned(), port.to_string())]);
                        let _ = socket
                            .write_all(&latin1_bytes(&fill_text(&canned, &vars)))
                            .await;
                        return Ok(());
                    }
                    let status = line
                        .split_once("status=")
                        .map(|(_, rest)| {
                            rest.chars()
                                .take_while(char::is_ascii_digit)
                                .collect::<String>()
                        })
                        .unwrap_or_else(|| "200".to_owned());
                    let body = "{\"from\":\"dashboard\"}";
                    let _ = socket
                        .write_all(
                            format!(
                                "HTTP/1.1 {status} X\r\nContent-Type: application/json; charset=utf-8\r\n\
                                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .await;
                    return Ok(());
                }
            });
        }
        Ok(())
    });
    port
}

// ─── the run ─────────────────────────────────────────────────────────────────

/// `{{a.chatId}}`, `{{port}}`, `{{rep:x:100}}`.
fn fill_text(value: &str, vars: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("{{") {
        let Some(end) = rest[start..].find("}}") else {
            break;
        };
        out.push_str(&rest[..start]);
        let name = &rest[start + 2..start + end];
        if let Some(spec) = name.strip_prefix("rep:") {
            let (piece, times) = spec.split_once(':').unwrap();
            out.push_str(&piece.repeat(times.parse().unwrap()));
        } else if let Some(found) = vars.get(name) {
            out.push_str(found);
        } else {
            out.push_str(&rest[start..start + end + 2]);
        }
        rest = &rest[start + end + 2..];
    }
    out.push_str(rest);
    out
}

fn fill(value: &Value, vars: &HashMap<String, String>) -> Value {
    match value {
        // Without a name to fill in, the text keeps its lone surrogates.
        Value::String(s) if s.to_string_lossy().contains("{{") => {
            text(&fill_text(&s.to_string_lossy(), vars))
        }
        Value::Array(items) => Value::Array(items.iter().map(|v| fill(v, vars)).collect()),
        Value::Object(map) => {
            let mut out = Object::new();
            for (key, item) in map.iter() {
                out.insert(key.clone(), fill(item, vars));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn list(value: Option<&Value>) -> Vec<Value> {
    value
        .and_then(Value::as_array)
        .map(<[Value]>::to_vec)
        .unwrap_or_default()
}

fn strings(value: Option<&Value>) -> Option<Vec<String>> {
    value.map(|v| v.as_array().unwrap().iter().map(lossy).collect())
}

fn files_of(root: &str, setup: &Value) {
    if let Some(Value::Object(files)) = get(setup, "files") {
        for (name, content) in files.iter() {
            let path = format!("{root}/{}", name.to_string_lossy());
            std::fs::create_dir_all(std::path::Path::new(&path).parent().unwrap()).unwrap();
            std::fs::write(path, lossy(content)).unwrap();
        }
    }
}

async fn run_scenario(scenario: Value, root: String) -> Value {
    let setup = get(&scenario, "setup").cloned().unwrap_or(object([]));
    let name = string(&scenario, "name").unwrap();
    let slug: String = {
        let mut out = String::new();
        for c in name.chars() {
            if c.is_ascii_alphanumeric() {
                out.push(c);
            } else if !out.ends_with('-') {
                out.push('-');
            }
        }
        out
    };
    let dir = sb_js::path::join(&[&root, &slug]);
    std::fs::create_dir_all(format!("{dir}/static/assets")).unwrap();
    files_of(&dir, &setup);
    std::env::set_current_dir(&dir).unwrap();

    let events: Events = Rc::default();
    let env_of = |name: &str| get(&setup, "env").and_then(|e| string(e, name));
    let mut env = sb_log::runtime_paths::Env::default();
    env.insert("PATH".into(), "/usr/bin:/bin".into());
    // Windows' `os.tmpdir()` reads TEMP, and answers nothing usable without it.
    if cfg!(windows) {
        let temp = std::env::temp_dir().to_string_lossy().into_owned();
        env.insert("TEMP".into(), temp);
    }
    env.insert(
        "WEB_TRUSTED_ORIGINS".into(),
        env_of("WEB_TRUSTED_ORIGINS").unwrap_or_default(),
    );
    env.insert("SECRET_API_KEY".into(), "not-for-children".into());

    let replies = get(&setup, "replies").cloned().unwrap_or(object([]));
    let dashboard_port = if get(&setup, "noDashboard").is_some() {
        dashboard(events.clone(), replies).await;
        1
    } else {
        dashboard(events.clone(), replies).await
    };

    let options = WebChannelOptions {
        bind_host: Some("127.0.0.1".to_owned()),
        dashboard_auth_token: string(&setup, "token"),
        trusted_origins: strings(get(&setup, "trustedOrigins")),
        allowed_hosts: strings(get(&setup, "allowedHosts")),
        ..WebChannelOptions::default()
    };
    let packaged = format!("{}/src/channels/web/static", env!("CARGO_MANIFEST_DIR"));
    // The packaged directory first: it is the one served when no portal is built.
    let candidates = vec![packaged];
    let mut deps = WebChannelDeps::new(
        sb_sqlite::Db::spawn().unwrap(),
        env,
        candidates,
        format!("{dir}/home"),
    );
    deps.host = Rc::new(Npm {
        mode: string(&setup, "npm").unwrap_or_else(|| "ok".to_owned()),
        events: events.clone(),
    });
    let channel = WebChannel::new(0.0, f64::from(dashboard_port), options, deps).unwrap();
    if get(&setup, "packagedStatic").is_none() {
        channel
            .set_static_dir(string(&setup, "staticDir").unwrap_or_else(|| format!("{dir}/static")));
    }
    let vars: Rc<RefCell<HashMap<String, String>>> = Rc::default();

    let slow = get(&setup, "slow").map_or(0.0, sb_replay::to_number);
    let handler = string(&setup, "handler");
    if handler.as_deref() != Some("none") {
        let events = events.clone();
        let failing = handler.as_deref() == Some("fail");
        channel.on_message(Rc::new(move |msg| {
            let said = msg.text.to_string_lossy().to_string();
            let units = msg.text.units().len();
            let shown = if units > 200 {
                let mut shown = JsString::from(format!("{units} units: "));
                shown.push(&JsString::from_units(
                    msg.text.units()[units - 120..].to_vec(),
                ));
                shown
            } else {
                msg.text.clone()
            };
            events
                .borrow_mut()
                .push(object([("handler", describe::message(&msg, shown))]));
            let fail = failing || said.contains("FAIL");
            let events = events.clone();
            Box::pin(async move {
                if slow > 0.0 {
                    sleep(slow).await;
                    events.borrow_mut().push(object([("handled", text(&said))]));
                }
                if fail {
                    Err(AppError::new("request timed out while asking the provider"))
                } else {
                    Ok(())
                }
            })
        }));
    }
    let bus = string(&setup, "bus");
    if bus.as_deref() != Some("none") {
        let events = events.clone();
        let subscribed = bus.as_deref() == Some("subscribed");
        channel.set_workspace_bus_emitter(Some(Rc::new(move |name, payload| {
            events
                .borrow_mut()
                .push(object([("bus", text(name)), ("payload", payload)]));
            subscribed.then_some(true)
        })));
    }
    if let Some(owners) = get(&setup, "resolver").cloned() {
        let events = events.clone();
        let vars = vars.clone();
        channel.set_task_owner_resolver(Rc::new(move |task_id: String| {
            events
                .borrow_mut()
                .push(object([("resolve", text(&task_id))]));
            let owner = owners.get(task_id.as_str()).map(lossy);
            let answer = match owner.as_deref() {
                Some("throw") => Err(AppError::new("store is down")),
                Some(owner) => Ok(Some(
                    vars.borrow()
                        .get(owner)
                        .cloned()
                        .unwrap_or_else(|| owner.to_owned()),
                )),
                None => Ok(None),
            };
            Box::pin(async move {
                if slow > 0.0 {
                    sleep(slow).await;
                }
                answer
            })
        }));
    }
    if let Some(provider) = string(&setup, "provider") {
        let events = events.clone();
        channel.set_build_status_provider(Some(Rc::new(move |measure| {
            events
                .borrow_mut()
                .push(object([("provider", Value::Bool(measure))]));
            let answer = if provider == "fail" {
                Err(AppError::new("measurement failed"))
            } else {
                Ok(object([
                    ("measured", Value::Bool(measure)),
                    ("gate", text("green")),
                ]))
            };
            Box::pin(async move {
                if slow > 0.0 {
                    sleep(slow).await;
                }
                answer
            })
        })));
    }
    channel.set_feedback_handler(Some(Rc::new(Feedback(events.clone()))));
    if get(&setup, "postSetup").is_some() {
        let events = events.clone();
        channel.set_post_setup_bootstrap_handler(Some(Rc::new(move |context| {
            events
                .borrow_mut()
                .push(object([("bootstrap", describe::bootstrap(&context))]));
            Box::pin(async { Ok(()) })
        })));
    }

    channel.connect().await.unwrap();
    let port = channel.bound_port();
    vars.borrow_mut().insert("port".into(), port.to_string());
    vars.borrow_mut().insert("root".into(), dir.clone());
    vars.borrow_mut()
        .insert("dashboardPort".into(), dashboard_port.to_string());

    let mut clients: Vec<(String, Client)> = Vec::new();
    let mut transcript = Vec::new();
    let mut marks = 0;
    let mark_of = |n: usize| format!("~mark~{name}~{n}");
    let mark = |marks: &mut usize| {
        *marks += 1;
        let _ = sb_log::get_logger()
            .unwrap()
            .info(mark_of(*marks).as_str(), None);
    };
    mark(&mut marks);

    for (index, raw) in list(get(&scenario, "steps")).iter().enumerate() {
        let step = fill(raw, &vars.borrow());
        let client = |key: &str| {
            let name = string(&step, key).unwrap();
            &clients.iter().find(|(n, _)| *n == name).unwrap().1
        };
        if let Some(who) = string(&step, "open") {
            let new = Client::open(port).await;
            let mut headers: Vec<(String, String)> = vec![
                ("Host".into(), format!("127.0.0.1:{port}")),
                ("Upgrade".into(), "websocket".into()),
                ("Connection".into(), "Upgrade".into()),
                (
                    "Sec-WebSocket-Key".into(),
                    "dGhlIHNhbXBsZSBub25jZQ==".into(),
                ),
                ("Sec-WebSocket-Version".into(), "13".into()),
            ];
            if let Some(Value::Object(extra)) = get(&step, "headers") {
                for (key, value) in extra.iter() {
                    let key = key.to_string_lossy().to_string();
                    match headers.iter_mut().find(|(k, _)| *k == key) {
                        Some(slot) => slot.1 = lossy(value),
                        None => headers.push((key, lossy(value))),
                    }
                }
            }
            let path = string(&step, "path").unwrap_or_else(|| "/ws".to_owned());
            let lines: String = headers
                .iter()
                .map(|(k, v)| format!("{k}: {v}\r\n"))
                .collect();
            new.write(format!("GET {path} HTTP/1.1\r\n{lines}\r\n").into_bytes());
            clients.retain(|(n, _)| *n != who);
            clients.push((who, new));
        } else if get(&step, "send").is_some() {
            let body = string(&step, "text")
                .unwrap_or_else(|| json::stringify(get(&step, "json").unwrap()).unwrap());
            client("send").write(frame(1, body.as_bytes(), true));
        } else if get(&step, "burst").is_some() {
            let bytes = list(get(&step, "frames"))
                .iter()
                .flat_map(|f| frame(1, lossy(f).as_bytes(), true))
                .collect();
            client("burst").write(bytes);
        } else if get(&step, "bytes").is_some() {
            let hex = string(&step, "hex").unwrap();
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            client("bytes").write(bytes);
        } else if get(&step, "frame").is_some() {
            let opcode = sb_replay::to_number(get(&step, "opcode").unwrap()) as u8;
            let fin = get(&step, "fin") != Some(&Value::Bool(false));
            let body = string(&step, "text").unwrap_or_default();
            client("frame").write(frame(opcode, body.as_bytes(), fin));
        } else if get(&step, "drop").is_some() {
            client("drop").destroy();
        } else if let Some(line) = string(&step, "http") {
            let body = string(&step, "body");
            let mut lines = vec![line];
            lines.extend(list(get(&step, "headers")).iter().map(lossy));
            if get(&step, "noHost").is_none() {
                let host = string(&step, "host").unwrap_or_else(|| format!("127.0.0.1:{port}"));
                lines.push(format!("Host: {host}"));
            }
            if let Some(body) = &body {
                lines.push(format!("Content-Length: {}", body.len()));
            }
            lines.push("Connection: close".to_owned());
            let mut request = latin1_bytes(&format!("{}\r\n\r\n", lines.join("\r\n")));
            request.extend(body.unwrap_or_default().into_bytes());
            let response = exchange(port, request).await;
            events.borrow_mut().push(object([("response", response)]));
        } else if let Some(raw) = get(&step, "raw") {
            let parts = match raw {
                Value::Array(parts) => parts.iter().map(|p| latin1_bytes(&lossy(p))).collect(),
                one => vec![latin1_bytes(&lossy(one))],
            };
            let end = get(&step, "end") == Some(&Value::Bool(true));
            let hold = get(&step, "hold").map_or(700.0, sb_replay::to_number);
            let response = raw_exchange(port, parts, end, hold).await;
            events.borrow_mut().push(object([("response", response)]));
        } else if let Some(method) = string(&step, "call") {
            call(&channel, &method, &list(get(&step, "args")), &events, &vars).await;
        }
        let wait = get(&step, "wait").map_or(SETTLE, sb_replay::to_number);
        sleep(wait).await;

        let mut got = Object::new();
        for (who, client) in &clients {
            let items = std::mem::take(&mut client.received.borrow_mut().got);
            for item in &items {
                let Some(Ok(parsed)) = item.strip_prefix("text:").map(json::parse) else {
                    continue;
                };
                let kind = string(&parsed, "type").unwrap_or_default();
                let mut vars = vars.borrow_mut();
                if kind == "connected" {
                    for key in ["chatId", "reconnectToken", "profileId", "profileToken"] {
                        if let Some(value) = string(&parsed, key) {
                            vars.insert(format!("{who}.{key}"), value);
                        }
                    }
                }
                if kind == "confirmation" {
                    vars.insert("confirmId".into(), string(&parsed, "confirmId").unwrap());
                }
                if kind == "attachment" {
                    vars.insert("href".into(), string(&parsed, "href").unwrap());
                }
                if let Some(id) = string(&parsed, "messageId") {
                    vars.insert(format!("{who}.messageId"), id);
                }
            }
            if !items.is_empty() {
                got.insert(
                    who.as_str(),
                    Value::Array(items.iter().map(|i| text(i)).collect()),
                );
            }
        }
        mark(&mut marks);
        let ring = get_log_ring_buffer();
        let at = |n: usize| {
            ring.iter()
                .rposition(|e| e.message.to_string_lossy() == mark_of(n))
                .unwrap()
        };
        let logs: Vec<Value> = ring[at(marks - 1) + 1..at(marks)]
            .iter()
            .map(|e| {
                Value::Array(vec![
                    text(e.level.name()),
                    Value::String(e.message.clone()),
                    e.meta.clone().map_or(Value::Null, Value::Object),
                ])
            })
            .collect();
        transcript.push(object([
            ("step", Value::from(index as f64)),
            ("got", Value::Object(got)),
            (
                "events",
                Value::Array(events.borrow_mut().drain(..).collect()),
            ),
            ("logs", Value::Array(logs)),
        ]));
    }

    for (_, client) in &clients {
        client.destroy();
    }
    let _ = channel.disconnect().await;
    mask(
        &Value::Array(transcript),
        &dir,
        &port.to_string(),
        &dashboard_port.to_string(),
    )
}

async fn call(
    channel: &WebChannel,
    method: &str,
    args: &[Value],
    events: &Events,
    vars: &Rc<RefCell<HashMap<String, String>>>,
) {
    let word = |i: usize| lossy(&args[i]);
    let units = |i: usize| match &args[i] {
        Value::String(s) => s.clone(),
        other => JsString::from(lossy(other)),
    };
    let result: Result<(), AppError> = match method {
        "sendAttachment" => {
            let spec = &args[1];
            let attachment = Attachment {
                r#type: match string(spec, "type").unwrap().as_str() {
                    "image" => AttachmentType::Image,
                    _ => AttachmentType::File,
                },
                name: string(spec, "name").unwrap(),
                url: string(spec, "url"),
                data: string(spec, "dataText").map(String::into_bytes),
                mime_type: string(spec, "mimeType"),
                size: get(spec, "size").map(sb_replay::to_number),
            };
            channel.send_attachment(&word(0), attachment).await
        }
        "requestConfirmation" => {
            let req = &args[0];
            let request = ConfirmationRequest {
                chat_id: string(req, "chatId").unwrap(),
                user_id: None,
                question: string(req, "question").unwrap().into(),
                options: list(get(req, "options"))
                    .iter()
                    .map(|o| lossy(o).into())
                    .collect(),
                details: string(req, "details").map(Into::into),
            };
            let channel = channel.clone();
            let events = events.clone();
            sb_rt::detach("confirmation", async move {
                let asked = async move { channel.request_confirmation(request).await };
                let answer = sb_rt::start(asked).await.unwrap();
                events
                    .borrow_mut()
                    .push(object([("confirmed", Value::String(answer))]));
                Ok(())
            });
            Ok(())
        }
        "startStreamingMessage" => {
            let id = channel.start_streaming_message(&word(0)).await;
            id.map(|id| {
                vars.borrow_mut().insert("streamId".into(), id.unwrap());
            })
        }
        "updateStreamingMessage" => {
            channel
                .update_streaming_message(&word(0), &word(1), &units(2))
                .await
        }
        "finalizeStreamingMessage" => {
            channel
                .finalize_streaming_message(&word(0), &word(1), &units(2))
                .await
        }
        "sendMarkdownDelivered" => {
            let delivered = channel.send_markdown_delivered(&word(0), &units(1)).await;
            events
                .borrow_mut()
                .push(object([("delivered", Value::Bool(delivered))]));
            Ok(())
        }
        "sendMarkdown" => {
            let options: Option<SendMarkdownOptions> = args.get(2).map(describe::markdown_options);
            channel.send_markdown(&word(0), &units(1), options).await
        }
        "sendText" => channel.send_text(&word(0), &units(1)).await,
        "sendSystemMessage" => {
            let (chat, said) = (word(0), units(1));
            channel.send_system_message(&chat, &said).unwrap().await
        }
        "sendTypingIndicator" => channel.send_typing_indicator(&word(0)).await,
        "sendTypingStop" => {
            channel.send_typing_stop(&word(0));
            Ok(())
        }
        "claimsChatId" => {
            let claims = channel.claims_chat_id(&word(0)).unwrap_or(false);
            events
                .borrow_mut()
                .push(object([("claims", Value::Bool(claims))]));
            Ok(())
        }
        "instanceStandingOf" => {
            let who = &args[0];
            let caller = ChatCaller {
                chat_id: string(who, "chatId").unwrap(),
                user_id: string(who, "userId"),
                channel_type: string(who, "channelType"),
            };
            let standing = channel.instance_standing_of(&caller);
            events
                .borrow_mut()
                .push(object([("standing", describe::standing(standing))]));
            Ok(())
        }
        "broadcastRaw" => {
            let frame = match &args[0] {
                Value::String(s) => s.to_string_lossy().to_string(),
                other => json::stringify(other).unwrap(),
            };
            channel.broadcast_raw(&frame);
            Ok(())
        }
        "broadcastBuildStatus" => {
            channel.clone().broadcast_build_status().await;
            Ok(())
        }
        "disconnect" => channel.disconnect().await,
        other => panic!("no method {other}"),
    };
    if let Err(error) = result {
        events
            .borrow_mut()
            .push(object([("threw", text(&error.message))]));
    }
}

// ─── masking ─────────────────────────────────────────────────────────────────

mod mask_support {
    include!("w10_web1_support/mask.rs");
}
use mask_support::mask;

#[test]
fn the_scenarios_of_the_original_run_the_same_on_the_port() {
    // `SB_FIXTURE`: another recording of the same shape, such as the portal probe.
    let fixtures = match std::env::var("SB_FIXTURE") {
        Ok(fixture) => vec![fixture],
        Err(_) => ["transcripts.json", "held-out.json"]
            .map(|name| {
                let root = env!("CARGO_MANIFEST_DIR");
                format!("{root}/../../fixtures/sb-web/W10-WEB1/{name}")
            })
            .to_vec(),
    };
    let cases = fixtures
        .iter()
        .flat_map(|fixture| sb_replay::load_here(std::path::Path::new(fixture)).unwrap());
    let root = std::env::temp_dir().join(format!("sb-web-replay-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let root = sb_log::node_fs::canonicalize(&root)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    create_logger("debug", &format!("{root}/test.log")).unwrap();
    let before = std::env::current_dir().unwrap();
    let only = std::env::var("SB_ONLY").ok();
    let cases: Vec<_> = cases
        .filter(|c| only.as_ref().is_none_or(|o| c.name == *o))
        .collect();

    let mut failures = Vec::new();
    for case in &cases {
        let scenario = case.input.clone();
        let root = root.clone();
        let actual = sb_rt::run(async move { run_scenario(scenario, root).await }).unwrap();
        let Outcome::Ok(expected) = &case.expect else {
            panic!("{}: recorded as a failure", case.name);
        };
        let expected = mask_support::comparable(expected);
        if let Some(diff) = mask_support::difference(&expected, &actual) {
            failures.push(format!("{}: {diff}", case.name));
        }
    }
    std::env::set_current_dir(before).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(
        failures.is_empty(),
        "{} of {} scenarios differ:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}
