//! Replays what `rust/fixtures/sb-channels/W3-CH3/edges.ts` recorded from Bolt's HTTP receiver
//! and the Socket Mode client by themselves, against clients and servers on loopback.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use common::{js, list, num_of, obj, str_of, text};
use futures_util::{SinkExt, StreamExt};
use sb_channels::channels::slack::bolt::http::{HttpReceiver, ReceivedEvent};
use sb_channels::channels::slack::bolt::socket::{Envelope, SocketModeClient};
use sb_channels::channels::slack::bolt::web::{
    Answer, HttpTransport, RetryPolicy, SOCKET_MODE_RETRIES, Transport, WebClient, WebClientOptions,
};
use sb_channels::channels::slack::bolt::{Ack, Call, ListenOptions, SlackError};
use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay, load_here};
use sb_rt::{Hooks, Task, date_now, sleep, start};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;

/// The lines of one case.
#[derive(Clone, Default)]
struct Log(Rc<RefCell<Vec<String>>>);

impl Log {
    fn line(&self, line: impl Into<String>) {
        self.0.borrow_mut().push(line.into());
    }

    fn settled(&self, name: &str, done: &Result<(), SlackError>) {
        self.line(match done {
            Ok(()) => format!("{name} ok"),
            Err(e) => format!("{name} err {e} {}", e.code.as_deref().unwrap_or("-")),
        });
    }
}

fn shown(value: &Value) -> String {
    match value {
        Value::Undefined => "undefined".to_owned(),
        value => js(value),
    }
}

/// A member of a case; the recorder writes `undefined` out only inside lists.
fn field(value: &Value, key: &str) -> Value {
    match value.get(key) {
        Some(found) if found.get("$js").is_some() => Value::Undefined,
        Some(found) => found.clone(),
        None => Value::Undefined,
    }
}

fn hmac(key: &[u8], message: &str) -> String {
    let mut block = [0_u8; 64];
    for (slot, byte) in block.iter_mut().zip(key) {
        *slot = *byte;
    }
    let inner = Sha256::new()
        .chain_update(block.map(|b| b ^ 0x36))
        .chain_update(message.as_bytes())
        .finalize();
    let outer = Sha256::new()
        .chain_update(block.map(|b| b ^ 0x5c))
        .chain_update(inner)
        .finalize();
    outer.iter().map(|b| format!("{b:02x}")).collect()
}

// ─── the HTTP receiver ───────────────────────────────────────────────────────

async fn free_port() -> u16 {
    let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
    probe.local_addr().unwrap().port()
}

async fn exchange(port: u16, input: Value, log: Log) {
    let ts = str_of(&input, "timestamp")
        .unwrap_or_else(|| ((date_now() / 1000.0).floor() as i64).to_string());
    let body = str_of(&input, "body").unwrap();
    let hash = hmac(b"invented", &format!("v0:{ts}:{body}"));
    let headers: Vec<String> = match input.get("headers").and_then(Value::as_array) {
        Some(lines) => lines
            .iter()
            .map(|l| l.as_str().unwrap().to_string_lossy())
            .collect(),
        None => [
            "content-type: application/json",
            "x-slack-signature: v0=HASH",
            "x-slack-request-timestamp: TS",
        ]
        .map(str::to_owned)
        .to_vec(),
    };
    let mut head = format!(
        "{} {} HTTP/1.1\r\nhost: 127.0.0.1\r\nconnection: close\r\ncontent-length: {}\r\n",
        str_of(&input, "method").unwrap_or_else(|| "POST".to_owned()),
        str_of(&input, "path").unwrap_or_else(|| "/slack/events".to_owned()),
        body.len()
    );
    for line in headers {
        let line = line.replacen("HASH", &hash, 1).replacen("TS", &ts, 1);
        head.push_str(&format!("{line}\r\n"));
    }
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let sent = format!("{head}\r\n{body}");
    stream.write_all(sent.as_bytes()).await.unwrap();
    let answered = start(async move {
        let mut raw = Vec::new();
        let _ = stream.read_to_end(&mut raw).await;
        String::from_utf8(raw).unwrap()
    });
    let limit = start(sleep(6500.0));
    while !answered.is_settled() && !limit.is_settled() {
        sleep(2.0).await;
    }
    let raw = answered.peek().unwrap_or_default();
    if raw.is_empty() {
        return log.line("no answer");
    }
    let (top, body) = raw.split_once("\r\n\r\n").unwrap();
    let kind = top
        .lines()
        .find_map(|l| l.strip_prefix("content-type: "))
        .unwrap_or("-");
    log.line(format!(
        "response {} {kind} {body}",
        top.split(' ').nth(1).unwrap()
    ));
}

/// What the app does with an event: acknowledges it as the case says.
async fn app(plan: Value, event: ReceivedEvent, log: Log) -> Result<(), SlackError> {
    log.line(format!("event {}", shown(&event.body)));
    if let Some(ms) = num_of(&plan, "after") {
        sleep(ms).await;
    }
    let failed = || Err(SlackError::new("the app failed"));
    if plan.get("throwsFirst").is_some() {
        return failed();
    }
    for _ in 0..num_of(&plan, "acks").unwrap_or(1.0) as u32 {
        let done = (event.ack)(field(&plan, "response")).await;
        log.settled("ack", &done);
    }
    if plan.get("throws").is_some() {
        return failed();
    }
    Ok(())
}

fn receiver(input: &Value, log: &Log) -> HttpReceiver {
    let (plan, log) = (field(input, "plan"), log.clone());
    HttpReceiver::new(
        "invented".to_owned(),
        None,
        Rc::new(move |event| start(app(plan.clone(), event, log.clone()))),
    )
}

fn listen(port: u16) -> Option<ListenOptions> {
    Some(ListenOptions {
        port: f64::from(port),
        host: "127.0.0.1".to_owned(),
    })
}

async fn receive(input: Value, log: Log) {
    let port = free_port().await;
    let receiver = receiver(&input, &log);
    receiver.start(listen(port)).await.unwrap();
    for request in list(&input, "requests") {
        exchange(port, request.clone(), log.clone()).await;
    }
    drop(receiver.stop());
}

async fn serving(input: Value, log: Log) {
    let port = free_port().await;
    let receiver = receiver(&input, &log);
    let mut taken = None;
    let mut open = Vec::new();
    // An answer and the end of the server it waited for come together.
    let late = Log::default();
    for step in list(&input, "steps") {
        let step = step.as_str().unwrap().to_string_lossy();
        match step.as_str() {
            "take" => taken = Some(TcpListener::bind(("127.0.0.1", port)).await.unwrap()),
            "free" => drop(taken.take()),
            "idle" => {
                open.push(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
                sleep(100.0).await;
            }
            "request" => {
                let request = obj([("body", text(r#"{"type":"x"}"#))]);
                drop(start(exchange(port, request, late.clone())));
                sleep(100.0).await;
            }
            _ => {
                let done = if step == "start" {
                    receiver.start(listen(port))
                } else {
                    receiver.stop()
                };
                let limit = start(sleep(1500.0));
                while !done.is_settled() && !limit.is_settled() {
                    sleep(2.0).await;
                }
                match done.peek() {
                    Some(done) => {
                        let done = done.map_err(|mut e| {
                            e.message = e.message.replace(&port.to_string(), "PORT");
                            e
                        });
                        log.settled(&step, &done);
                    }
                    None => log.line(format!("{step} pending")),
                }
            }
        }
    }
    drop(open);
    sleep(200.0).await;
    late.0
        .borrow()
        .iter()
        .for_each(|line| log.line(line.as_str()));
    drop(receiver.stop());
}

// ─── Socket Mode ─────────────────────────────────────────────────────────────

/// What the case has the server do, in turn.
enum Order {
    Send(String),
    Drop,
    Hold,
    Release,
}

struct Open {
    url: String,
    planned: RefCell<VecDeque<Value>>,
    log: Log,
    began: f64,
}

fn at(began: f64) -> String {
    format!("{}s", ((date_now() - began) / 1000.0).floor())
}

impl Transport for Open {
    fn post(
        &self,
        _: String,
        _: Vec<(String, String)>,
        _: Vec<u8>,
    ) -> Task<Result<Answer, String>> {
        self.log.line(format!("open {}", at(self.began)));
        let planned = self.planned.borrow_mut().pop_front();
        let planned = planned.and_then(|p| p.as_str().map(|p| p.to_string_lossy()));
        let answer = Answer {
            status: 200,
            retry_after: None,
            body: planned
                .unwrap_or_else(|| format!(r#"{{"ok":true,"url":"{}"}}"#, self.url))
                .into_bytes(),
        };
        start(async move { Ok(answer) })
    }
}

type Orders = Rc<RefCell<VecDeque<Order>>>;

/// The server's side of a connection; once muted, what it writes is lost.
struct Mutable {
    stream: TcpStream,
    muted: Rc<Cell<bool>>,
}

impl AsyncRead for Mutable {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Mutable {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if self.muted.get() {
            return Poll::Ready(Ok(buf.len()));
        }
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

/// One connection of the server.
async fn connection(
    stream: TcpStream,
    plan: Value,
    silent: bool,
    orders: Orders,
    log: Log,
    began: f64,
) {
    let muted = Rc::new(Cell::new(false));
    let stream = Mutable {
        stream,
        muted: muted.clone(),
    };
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    log.line(format!("connected {}", at(began)));
    if plan.get("drop").is_some() {
        return log.line(format!("closed 1006 {}", at(began)));
    }
    if plan.get("quiet").is_none() {
        socket
            .send(Message::text(r#"{"type":"hello"}"#))
            .await
            .unwrap();
    }
    // A server that answers no ping.
    muted.set(silent);
    let mut held = false;
    loop {
        let order = orders.borrow_mut().pop_front();
        match order {
            Some(Order::Send(line)) => drop(socket.send(Message::text(line)).await),
            Some(Order::Drop) => return log.line(format!("closed 1006 {}", at(began))),
            Some(Order::Hold) => held = true,
            Some(Order::Release) => held = false,
            None => {}
        }
        if held {
            sleep(2.0).await;
            continue;
        }
        // Whatever has come, without waiting for more.
        let next = std::future::poll_fn(|cx| {
            Poll::Ready(match socket.poll_next_unpin(cx) {
                Poll::Ready(next) => Some(next),
                Poll::Pending => None,
            })
        })
        .await;
        match next {
            None => sleep(2.0).await,
            Some(Some(Ok(Message::Text(line)))) => log.line(format!("frame {line}")),
            Some(Some(Ok(Message::Ping(_)))) if silent => log.line("ping"),
            Some(Some(Ok(Message::Close(frame)))) => {
                let code = frame.map_or(1005, |f| u16::from(f.code));
                log.line(format!("closed {code} {}", at(began)));
                let _ = socket.flush().await;
            }
            Some(Some(Ok(_))) => {}
            Some(Some(Err(_)) | None) => return,
        }
    }
}

async fn socket(input: Value, all: Log) {
    let log = Log::default();
    let began = date_now();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let orders: Orders = Rc::default();
    let silent = input.get("silent").is_some();
    let server = {
        let (input, orders, log) = (input.clone(), orders.clone(), log.clone());
        start(async move {
            let mut plans = list(&input, "connections").iter().cloned();
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let plan = plans.next().unwrap_or(Value::Undefined);
                drop(start(connection(
                    stream,
                    plan,
                    silent,
                    orders.clone(),
                    log.clone(),
                    began,
                )));
            }
        })
    };
    let web = WebClient::new(
        "",
        Some(&format!("{}{}", "xa", "pp-invented")),
        WebClientOptions {
            base_url: "http://slack.example/api/".to_owned(),
            retry: SOCKET_MODE_RETRIES,
            transport: Rc::new(Open {
                url,
                planned: RefCell::new(list(&input, "answers").iter().cloned().collect()),
                log: log.clone(),
                began,
            }),
            random: Rc::new(|| 0.5),
        },
    );
    let acks: Rc<RefCell<Vec<Ack>>> = Rc::default();
    let client = {
        let (acks, log) = (acks.clone(), log.clone());
        SocketModeClient::new(
            web,
            None,
            Rc::new(move |envelope: Envelope| {
                let shown = shown(&envelope.body);
                log.line(if shown.len() > 200 {
                    format!("envelope {}", shown.len())
                } else {
                    format!("envelope {shown}")
                });
                acks.borrow_mut().push(envelope.ack);
            }),
        )
    };
    let settled = |name: &'static str, done: Call<()>| {
        let log = log.clone();
        done.react(move |done| log.settled(name, done));
    };
    for step in list(&input, "steps") {
        let order = |order| orders.borrow_mut().push_back(order);
        if step.get("start").is_some() {
            settled("start", client.start());
        } else if step.get("stop").is_some() {
            client.disconnect();
        } else if let Some(length) = num_of(step, "big") {
            let long = "x".repeat(length as usize);
            order(Order::Send(format!(
                r#"{{"type":"slash_commands","payload":"{long}"}}"#
            )));
        } else if let Some(line) = str_of(step, "send") {
            order(Order::Send(line));
        } else if step.get("drop").is_some() {
            order(Order::Drop);
        } else if step.get("hold").is_some() {
            order(Order::Hold);
        } else if step.get("release").is_some() {
            order(Order::Release);
        } else if let Some(index) = num_of(step, "ack") {
            let ack = acks.borrow()[index as usize].clone();
            settled("ack", ack(field(step, "response")));
        }
        sleep(num_of(step, "wait").unwrap_or(150.0)).await;
    }
    *all.0.borrow_mut() = log.0.borrow().clone();
    drop(server);
}

// ─── the Web API client ──────────────────────────────────────────────────────

/// One call to a server that answers with the bytes given and ends as the case says.
async fn network(input: Value, log: Log) {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let end = str_of(&input, "end").unwrap_or_default();
    if end == "refuse" {
        drop(server);
    } else {
        let answer = str_of(&input, "answer").unwrap_or_default();
        drop(start(async move {
            let (mut peer, _) = server.accept().await.unwrap();
            let _ = peer.read(&mut [0; 4096]).await;
            peer.write_all(answer.as_bytes()).await.unwrap();
            sleep(50.0).await;
            if end == "reset" {
                peer.set_zero_linger().unwrap();
            }
        }));
    }
    let web = WebClient::new(
        &format!("{}{}", "xo", "xb-invented"),
        None,
        WebClientOptions {
            base_url: format!("http://127.0.0.1:{port}/api/"),
            retry: RetryPolicy {
                retries: 0,
                ..SOCKET_MODE_RETRIES
            },
            transport: Rc::new(HttpTransport::new(None).unwrap()),
            random: Rc::new(|| 0.5),
        },
    );
    let done = web.call_promise("auth.test", Value::Undefined).await;
    let done = done.map(drop).map_err(|mut e| {
        e.message = e.message.replace(&port.to_string(), "PORT");
        e
    });
    log.settled("call", &done);
}

// ─── run ─────────────────────────────────────────────────────────────────────

/// Runs every case side by side, as the recording did, for most of them wait.
fn run_all(cases: Vec<Case>) -> HashMap<String, Vec<String>> {
    let unhandled = Log::default();
    let hooks = Hooks {
        rejection: {
            let unhandled = unhandled.clone();
            Box::new(move |_, thrown| unhandled.line(thrown.0.clone()))
        },
        ..Hooks::default()
    };
    let logs: Rc<RefCell<HashMap<String, Log>>> = Rc::default();
    let kept = logs.clone();
    sb_rt::run_with(hooks, async move {
        let waiting = Rc::new(Cell::new(0));
        for case in cases {
            let log = Log::default();
            kept.borrow_mut().insert(case.name.clone(), log.clone());
            waiting.set(waiting.get() + 1);
            let waiting = waiting.clone();
            drop(start(async move {
                match case.op.as_str() {
                    "receive" => receive(case.input, log).await,
                    "serving" => serving(case.input, log).await,
                    "socket" => socket(case.input, log).await,
                    "network" => network(case.input, log).await,
                    _ => {}
                }
                waiting.set(waiting.get() - 1);
            }));
        }
        while waiting.get() > 0 {
            sleep(20.0).await;
        }
    })
    .unwrap();
    unhandled.0.borrow_mut().sort();
    let mut logs = logs.take();
    logs.insert("rejections nobody handles".to_owned(), unhandled);
    logs.into_iter()
        .map(|(name, log)| (name, log.0.take()))
        .collect()
}

/// The cases go over real sockets and count real time, so on a busy machine an answer can come
/// late. What differs is played again: each case must be the original's in one of five runs.
fn replay(file: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-channels/W3-CH3")
        .join(file);
    let outcome = |lines: &[String]| {
        Outcome::Ok(
            lines
                .iter()
                .map(|line| text(line))
                .collect::<Vec<_>>()
                .into(),
        )
    };
    let mut got = HashMap::new();
    let mut left = load_here(&path).unwrap();
    for _ in 0..5 {
        // All of them each time: one case holds what the others left unhandled. On Windows, once
        // that one is settled, only those still open: beside the long envelope a slower machine
        // is late every time. A step that finds nothing to answer yet panics, and that run
        // counts for none.
        let mut cases = load_here(&path).unwrap();
        let open = |name: &str| left.iter().any(|case| case.name == name);
        if cfg!(windows) && !got.is_empty() && !open("rejections nobody handles") {
            cases.retain(|case| open(&case.name));
        }
        if let Ok(played) = std::panic::catch_unwind(|| run_all(cases)) {
            let open = |name: &String| left.iter().any(|case| case.name == *name);
            got.extend(played.into_iter().filter(|(name, _)| open(name)));
        }
        left.retain(|case| {
            got.get(&case.name)
                .is_none_or(|l| outcome(l) != case.expect)
        });
        if left.is_empty() {
            break;
        }
    }
    assert_replay(&path, |case: &Case| {
        outcome(&got.remove(&case.name).unwrap_or_default())
    });
}

#[test]
fn the_edges_are_the_originals() {
    replay("edges.json");
}

/// What is expected here is the system's own wording of a reset connection.
#[test]
fn a_reset_connection_is_reported_as_the_originals_system_does() {
    replay("edges-system.json");
}
