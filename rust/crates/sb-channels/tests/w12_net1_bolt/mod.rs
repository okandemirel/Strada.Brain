//! Plays the cases `fixtures/sb-net/W12-NET1/bolt-lines.ts` recorded and compares the console
//! lines. The Slack it plays runs on threads of its own.

#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::io::{ErrorKind, Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use sb_channels::channels::slack::bolt::app::{App, Environment};
use sb_channels::channels::slack::bolt::console::test_hooks;
use sb_channels::channels::slack::bolt::web::HttpTransport;
use sb_channels::channels::slack::bolt::{
    AppOptions, BoltApp as _, ListenOptions, SlackError, Upload,
};
use sb_rt::sleep;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio_tungstenite::tungstenite::{self, Message};

/// What the fake Slack of one case is told to do.
struct World {
    case: Value,
    asked: Mutex<HashMap<String, usize>>,
    socket_url: Mutex<String>,
    /// Set to close the sockets from the server's end.
    close: Mutex<bool>,
}

fn listener() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    (listener, address)
}

/// A request's head and body.
fn read_request(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut read = Vec::new();
    loop {
        if let Some(end) = read.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&read[..end]).into_owned();
            let length = head
                .lines()
                .filter_map(|l| l.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if read.len() >= end + 4 + length {
                return Some((head, read.split_off(end + 4)));
            }
        }
        let mut chunk = [0; 4096];
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(count) => read.extend_from_slice(&chunk[..count]),
        }
    }
}

/// The Web API.
fn api(world: Arc<World>) -> String {
    let (listener, address) = listener();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let (world, mut stream) = (world.clone(), stream.unwrap());
            thread::spawn(move || {
                while let Some((head, _)) = read_request(&mut stream) {
                    let path = head.split(' ').nth(1).unwrap();
                    let method = path.rsplit('/').next().unwrap().to_owned();
                    let at = {
                        let mut asked = world.asked.lock().unwrap();
                        let count = asked.entry(method.clone()).or_default();
                        *count += 1;
                        *count - 1
                    };
                    let reply = match world.case["replies"][&method].as_array() {
                        Some(list) => list[at.min(list.len() - 1)].clone(),
                        None if method == "auth.test" => json!({"body": {
                            "ok": true, "user_id": "U0", "bot_id": "B1", "team_id": "T1"}}),
                        None if method == "apps.connections.open" => json!({"body": {
                            "ok": true, "url": *world.socket_url.lock().unwrap()}}),
                        None => json!({"body": {"ok": true}}),
                    };
                    let body = match &reply["body"] {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    };
                    let status = reply["status"].as_u64().unwrap_or(200);
                    let mut answer = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n",
                        sb_js::len16(&body)
                    );
                    for (name, value) in reply["headers"].as_object().into_iter().flatten() {
                        answer += &format!("{name}: {}\r\n", value.as_str().unwrap());
                    }
                    if stream
                        .write_all(format!("{answer}\r\n{body}").as_bytes())
                        .is_err()
                    {
                        return;
                    }
                }
            });
        }
    });
    format!("http://{address}/api/")
}

/// One connection of the WebSocket server.
fn serve_socket(world: &World, stream: TcpStream, first: bool) {
    let kind = world.case["socket"].as_str().unwrap();
    let Ok(mut socket) = tungstenite::accept(stream) else {
        return;
    };
    socket
        .send(Message::text(r#"{"type":"hello"}"#))
        .unwrap_or_default();
    // Reading through the library answers pings, so a server that does not pong reads the bytes
    // itself and answers the close frame only.
    let deaf = kind == "no pong";
    if first && kind == "no ping" {
        socket
            .send(Message::Ping(Default::default()))
            .unwrap_or_default();
    }
    socket
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(20)))
        .unwrap();
    let began = Instant::now();
    let mut pinged = began;
    let mut sent = false;
    loop {
        if *world.close.lock().unwrap() {
            let _ = socket.close(None);
            let _ = socket.flush();
        }
        if first && kind != "no ping" && pinged.elapsed() >= Duration::from_secs(1) {
            pinged = Instant::now();
            if socket.send(Message::Ping(Default::default())).is_err() {
                return;
            }
        }
        if first && !sent && began.elapsed() >= Duration::from_millis(300) {
            sent = true;
            for envelope in world.case["envelopes"].as_array().into_iter().flatten() {
                socket
                    .send(Message::text(envelope.to_string()))
                    .unwrap_or_default();
            }
            if kind == "garbage" {
                // Reserved bits set: no frame of the protocol.
                socket.get_mut().write_all(&[0xf1, 0x00]).unwrap();
            }
            if kind == "hang up" {
                return;
            }
        }
        if deaf {
            let mut chunk = [0; 4096];
            match socket.get_mut().read(&mut chunk) {
                Ok(0) => return,
                Ok(count) if closes(&chunk[..count]) => {
                    let _ = socket.get_mut().write_all(&[0x88, 0x02, 0x03, 0xe8]);
                    return;
                }
                Ok(_) => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => return,
            }
            continue;
        }
        match socket.read() {
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
    }
}

/// Whether a close frame is among a client's frames, which are masked and here short.
fn closes(mut frames: &[u8]) -> bool {
    while let [first, second, rest @ ..] = frames {
        if first & 0x0f == 0x8 {
            return true;
        }
        let length = 4 + usize::from(second & 0x7f);
        frames = rest.get(length..).unwrap_or_default();
    }
    false
}

/// Where the socket's URL points.
fn socket_server(world: Arc<World>) -> String {
    let kind = world.case["socket"].as_str().unwrap_or("none").to_owned();
    if kind == "none" || kind == "refused" {
        return "ws://127.0.0.1:1/socket".to_owned();
    }
    let (listener, address) = listener();
    thread::spawn(move || {
        let mut held = Vec::new();
        let mut first = true;
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            match kind.as_str() {
                "403" => {
                    let _ = read_request(&mut stream);
                    let _ =
                        stream.write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n");
                    held.push(stream);
                }
                "silent" => held.push(stream),
                _ => {
                    let world = world.clone();
                    let was_first = std::mem::replace(&mut first, false);
                    thread::spawn(move || serve_socket(&world, stream, was_first));
                }
            }
        }
    });
    format!("ws://{address}/socket")
}

fn hmac(key: &str, message: &str) -> String {
    let mut block = [0_u8; 64];
    for (slot, byte) in block.iter_mut().zip(key.bytes()) {
        *slot = byte;
    }
    let inner = Sha256::new()
        .chain_update(block.map(|b| b ^ 0x36))
        .chain_update(message.as_bytes())
        .finalize();
    Sha256::new()
        .chain_update(block.map(|b| b ^ 0x5c))
        .chain_update(inner)
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// One request to the receiver, and its wait of four seconds at most for the status.
fn send(port: u16, spec: &Value) -> thread::JoinHandle<()> {
    let spec = spec.clone();
    thread::spawn(move || {
        let body = spec["body"].as_str().unwrap_or("");
        let signature = spec["signature"].as_str().unwrap_or("");
        let now = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap();
        let ts = match signature {
            "stale" => "1000".to_owned(),
            "odd time" => "soon".to_owned(),
            _ => now.as_secs().to_string(),
        };
        let mut request = format!(
            "{} {} HTTP/1.1\r\nhost: x\r\nconnection: close\r\ncontent-type: {}\r\ncontent-length: {}\r\n",
            spec["method"].as_str().unwrap_or("POST"),
            spec["path"].as_str().unwrap_or("/slack/events"),
            spec["type"].as_str().unwrap_or("application/json"),
            sb_js::len16(body),
        );
        if signature != "none" {
            let version = if signature == "another version" {
                "v1"
            } else {
                "v0"
            };
            let hash = match signature {
                "bad" => "0".repeat(64),
                _ => hmac("invented", &format!("v0:{ts}:{body}")),
            };
            request += &format!("x-slack-signature: {version}={hash}\r\n");
            if signature != "no time" {
                request += &format!("x-slack-request-timestamp: {ts}\r\n");
            }
        }
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        stream
            .write_all(format!("{request}\r\n{body}").as_bytes())
            .unwrap();
        let _ = stream.read(&mut [0; 256]);
    })
}

fn masked(line: &str) -> String {
    let mut parts = line.split("127.0.0.1:");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let rest = part.trim_start_matches(|c: char| c.is_ascii_digit());
        out += "127.0.0.1:";
        out += if rest == part { "" } else { "{port}" };
        out += rest;
    }
    out.replace("127.0.0.1:{port}/api", "{api}")
}

/// What the recorder's app does with `/brain`.
fn listeners(app: &App, world: &Arc<World>) {
    let world = world.clone();
    app.error(Rc::new(|_| Box::pin(async { Ok(()) })));
    app.message(Rc::new(|_| Box::pin(async { Ok(()) })));
    app.command(
        "/brain",
        Rc::new(move |args| {
            let world = world.clone();
            Box::pin(async move {
                let does = world.case["listener"].as_str().unwrap_or("").to_owned();
                if does == "throw" {
                    return Err(SlackError::new("the listener's own"));
                }
                if does == "ack late" {
                    *world.close.lock().unwrap() = true;
                    sleep(1000.0).await;
                }
                (args.ack)(sb_js::json::Value::Undefined).await?;
                if does == "ack twice" {
                    (args.ack)(sb_js::json::Value::Undefined).await?;
                }
                Ok(())
            })
        }),
    );
}

async fn play(case: Value) {
    let world = Arc::new(World {
        case: case.clone(),
        asked: Mutex::default(),
        socket_url: Mutex::default(),
        close: Mutex::new(false),
    });
    let url = socket_server(world.clone());
    *world.socket_url.lock().unwrap() = url;
    let environment = {
        let mut environment = Environment::process(Rc::new(|| 0.5));
        environment.api_url = api(world.clone());
        environment
    };
    let requests = case["requests"].as_array().cloned();
    let make = || {
        let options = AppOptions {
            token: "invented-bot".to_owned(),
            signing_secret: "invented".to_owned(),
            app_token: Some("invented-app".to_owned()),
            socket_mode: requests.is_none(),
            port: None,
            agent: None,
        };
        let transport = Rc::new(HttpTransport::new(None).unwrap());
        App::new(options, &environment, transport).unwrap()
    };
    test_hooks::capture();
    let mut app = make();
    for _ in 1..case["apps"].as_u64().unwrap_or(1) {
        app = make();
    }
    listeners(&app, &world);
    let port = requests.is_some().then(|| listener().1.port());
    let started = app.start(port.map(|port| ListenOptions {
        port: f64::from(port),
        host: "127.0.0.1".to_owned(),
    }));
    if case["stop"] == true {
        sleep(500.0).await;
        app.stop_receiver();
    }
    let began = Instant::now();
    while !started.is_settled() && began.elapsed() < Duration::from_secs(4) {
        sleep(20.0).await;
    }
    for call in case["calls"].as_array().into_iter().flatten() {
        let method = format!("chat.{}", call[0].as_str().unwrap());
        let args = sb_js::json::parse(&call[1].to_string()).unwrap();
        app.client().call(&method, args).await.unwrap();
    }
    for filename in case["uploads"].as_array().into_iter().flatten() {
        let upload = Upload {
            channel_id: "C1".to_owned(),
            file: Rc::from(*b"x"),
            filename: filename.as_str().unwrap().into(),
            initial_comment: None,
            title: None,
            thread_ts: None,
        };
        let _ = app.client().upload(upload).await;
    }
    for spec in requests.iter().flatten() {
        let sent = send(port.unwrap(), spec);
        while !sent.is_finished() {
            sleep(5.0).await;
        }
        sent.join().unwrap();
    }
    sleep(case["watch"].as_f64().unwrap_or(300.0)).await;
    let told: Vec<(bool, String)> = test_hooks::taken()
        .into_iter()
        .map(|(out, line)| (out, masked(&line)))
        .collect();
    let expected: Vec<(bool, String)> = case["lines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| {
            let (stream, line) = (entry[0].as_str().unwrap(), entry[1].as_str().unwrap());
            let console = matches!(stream, "out" | "err") && !line.starts_with("(node:");
            console.then(|| (stream == "out", line.to_owned()))
        })
        .collect();
    assert_eq!(told, expected, "{}", case["name"]);
    app.stop_receiver();
}

/// One case after the other: Node numbers its loggers through the process, and so does the port.
pub fn play_all(fixture: &str) {
    let cases: Vec<Value> = serde_json::from_str(fixture).unwrap();
    let wanted = std::env::var("BOLT_CASE").ok();
    for case in cases {
        if wanted.as_deref().is_some_and(|w| case["name"] != w) {
            continue;
        }
        // Its own runtime: nothing of a case outlives it.
        // A refused token is a rejection nobody handles, as in the recording.
        let hooks = sb_rt::Hooks {
            rejection: Box::new(|_, _| {}),
            ..sb_rt::Hooks::default()
        };
        sb_rt::run_with(hooks, play(case)).unwrap();
    }
}
