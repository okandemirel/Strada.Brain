//! Replays what `rust/fixtures/sb-channels/W3-CH3/frames.ts` recorded from the original with the
//! real Bolt: the same steps against a fake Slack on loopback, comparing what arrives there.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use sb_channels::channels::slack::app::outbound::UploadOptions;
use sb_channels::channels::slack::app::{SlackChannel, SlackConfig, SlackDeps};
use sb_channels::channels::slack::bolt::app::{Environment, app_factory};
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver, IChannelSender,
};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType, ResponseAttribution, ResponseFeedbackPort,
};
use sb_js::JsString;
use sb_js::json::{self, Value};
use sb_replay::sink::{Reply, Request, Sink};
use sb_replay::{Case, Outcome, assert_replay};
use sb_rt::{Task, sleep, start};
use sha2::{Digest, Sha256};

#[derive(Default)]
struct Slack {
    wire: Mutex<Vec<String>>,
    frames: Mutex<Vec<String>>,
    plans: Mutex<HashMap<String, VecDeque<Reply>>>,
    connections: AtomicUsize,
}

/// Bytes as the recording wrote them: one character a byte.
fn latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

fn answer(slack: &Slack, request: &Request, origin: &str, socket: &str, posted: &mut u32) -> Reply {
    let path = request.target.as_str();
    if path.starts_with("/upload") || path.starts_with("/respond") {
        return Reply::json(200, "ok");
    }
    let method = path.trim_start_matches("/api/");
    let planned = slack
        .plans
        .lock()
        .unwrap()
        .get_mut(method)
        .and_then(VecDeque::pop_front);
    if let Some(planned) = planned {
        return planned;
    }
    let body = match method {
        "auth.test" => r#"{"ok":true,"user_id":"UBOT","bot_id":"BBOT"}"#.to_owned(),
        "apps.connections.open" => format!(r#"{{"ok":true,"url":"{socket}"}}"#),
        "chat.postMessage" => {
            *posted += 1;
            format!(r#"{{"ok":true,"ts":"1700000000.00000{posted}"}}"#)
        }
        "files.getUploadURLExternal" => {
            format!(r#"{{"ok":true,"upload_url":"{origin}/upload/1","file_id":"F1"}}"#)
        }
        "files.completeUploadExternal" => r#"{"ok":true,"files":[{"id":"F1"}]}"#.to_owned(),
        _ => r#"{"ok":true}"#.to_owned(),
    };
    Reply::json(200, &body)
}

fn recorded(request: &Request, origin: &str) -> String {
    let content_type = request.header("content-type").unwrap_or_default();
    let mut body = latin1(&request.body);
    let mut shown = content_type.to_owned();
    if let Some((kind, boundary)) = content_type.split_once("boundary=") {
        body = body.replace(boundary, "BOUNDARY");
        shown = format!("{kind}boundary=BOUNDARY");
    }
    js(&array([
        text(&request.method),
        text(&request.target),
        request.header("authorization").map_or(Value::Null, text),
        text(&shown),
        text(&body.replace(origin, "<origin>")),
    ]))
}

/// The socket mode server: says hello, records what it is sent and sends what the test asks.
fn serve_socket(listener: TcpListener, slack: Arc<Slack>, outgoing: Receiver<String>) {
    use tokio_tungstenite::tungstenite::{Error, Message, accept};
    let outgoing = Arc::new(Mutex::new(outgoing));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { return };
        let (slack, outgoing) = (slack.clone(), outgoing.clone());
        std::thread::spawn(move || {
            let control = stream.try_clone().unwrap();
            let mut socket = accept(stream).unwrap();
            control
                .set_read_timeout(Some(Duration::from_millis(5)))
                .unwrap();
            let mine = slack.connections.fetch_add(1, Ordering::SeqCst) + 1;
            let hello = r#"{"type":"hello","num_connections":1}"#;
            socket.send(Message::text(hello)).unwrap();
            loop {
                // Only the newest connection sends.
                if slack.connections.load(Ordering::SeqCst) == mine {
                    while let Ok(next) = outgoing.lock().unwrap().try_recv() {
                        let _ = socket.send(Message::text(next));
                    }
                }
                match socket.read() {
                    Ok(Message::Text(text)) => slack.frames.lock().unwrap().push(text.to_string()),
                    Ok(Message::Close(frame)) => {
                        let code = frame.map_or(1005, |f| u16::from(f.code));
                        slack.frames.lock().unwrap().push(format!("close {code}"));
                    }
                    Ok(_) => {}
                    Err(Error::Io(e))
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(_) => return,
                }
            }
        });
    }
}

struct Steps {
    slack: Arc<Slack>,
    seen: Cell<usize>,
    done: RefCell<HashMap<String, Value>>,
}

impl Steps {
    fn wire(&self) -> usize {
        self.slack.wire.lock().unwrap().len()
    }

    fn frames(&self) -> usize {
        self.slack.frames.lock().unwrap().len()
    }

    /// The channel's side since the last step.
    fn client(&self) -> Vec<String> {
        events()
            .into_iter()
            .skip(self.seen.get())
            .filter(|l| !l.starts_with("log debug"))
            .collect()
    }

    async fn until(&self, what: impl Fn(&Self) -> bool) {
        for _ in 0..1500 {
            if what(self) {
                break;
            }
            sleep(10.0).await;
        }
        assert!(
            what(self),
            "never happened: {:?} {:?} {:?}",
            self.slack.wire.lock().unwrap(),
            self.slack.frames.lock().unwrap(),
            self.client()
        );
        sleep(80.0).await;
    }

    fn step(&self, name: &str) {
        let lines = |v: Vec<String>| array(v.iter().map(|l| text(l)));
        let client = self.client();
        self.seen.set(events().len());
        let mut wire = std::mem::take(&mut *self.slack.wire.lock().unwrap());
        // As the recording does: requests in flight together arrive in either order.
        if name.ends_with(" connect") {
            wire.sort();
        }
        let frames = std::mem::take(&mut *self.slack.frames.lock().unwrap());
        let step = obj([
            ("wire", lines(wire)),
            ("frames", lines(frames)),
            ("client", lines(client)),
        ]);
        self.done.borrow_mut().insert(name.to_owned(), step);
    }
}

async fn watch<T>(name: &str, promise: Task<Result<T, sb_contracts::AppError>>)
where
    T: Clone + 'static,
{
    match promise.await {
        Ok(_) => log(format!("{name} ok")),
        Err(e) => log(format!("{name} err {e}")),
    }
}

struct Feedback;

impl ResponseFeedbackPort for Feedback {
    fn record_response(&self, _: &str, _: &str, _: ResponseAttribution) {}
    fn react(
        &self,
        r#type: ReactionType,
        target: ReactionTarget,
        _: Option<&str>,
        _: ReactionSource,
    ) -> bool {
        log(format!(
            "react {} {} {}",
            r#type.as_str(),
            target.chat_id,
            target.message_ref.unwrap_or_default()
        ));
        true
    }
}

fn make(origin: &str, socket_mode: bool, port: Option<u16>, ids: &Rc<Cell<u32>>) -> SlackChannel {
    let ids = ids.clone();
    let random: Rc<dyn Fn() -> f64> = Rc::new(|| 0.5);
    let deps = SlackDeps {
        app: app_factory(Environment {
            api_url: format!("{origin}/api/"),
            random: random.clone(),
        }),
        download: Rc::new(|_, _| Box::pin(async { Ok(None) })),
        random_uuid: Rc::new(move || {
            ids.set(ids.get() + 1);
            format!("{:08}-0000-4000-8000-000000000000", ids.get())
        }),
        random,
        env: Default::default(),
    };
    let config = SlackConfig {
        bot_token: format!("{}{}", "xo", "xb-invented"),
        signing_secret: "invented".to_owned(),
        app_token: socket_mode.then(|| format!("{}{}", "xa", "pp-invented")),
        socket_mode: (!socket_mode).then_some(false),
        port: port.map(f64::from),
        host: None,
        allowed_workspaces: Some(vec!["T1".to_owned()]),
        allowed_user_ids: Some(vec!["U1".to_owned()]),
    };
    let slack = SlackChannel::new(config, deps).unwrap();
    slack.on_message(Rc::new(|m| {
        Box::pin(async move {
            log(format!(
                "handler {} {} {}",
                m.chat_id,
                m.user_id,
                m.text.to_string_lossy()
            ));
            Ok(())
        })
    }));
    slack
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
    Sha256::new()
        .chain_update(block.map(|b| b ^ 0x5c))
        .chain_update(inner)
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Clone, Copy)]
struct Post<'a> {
    method: &'a str,
    path: &'a str,
    body: &'a str,
    content_type: &'a str,
    /// `None` leaves the signature out.
    signature: Option<Option<&'a str>>,
    age: i64,
}

fn request<'a>(path: &'a str, body: &'a str) -> Post<'a> {
    Post {
        method: "POST",
        path,
        body,
        content_type: "application/json",
        signature: Some(None),
        age: 0,
    }
}

/// One request to the receiver, from a thread of its own.
fn send(port: u16, post: Post<'_>) -> Result<String, std::io::Error> {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let ts = seconds - post.age;
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: {}\r\nContent-Length: {}\r\n",
        post.method,
        post.path,
        post.content_type,
        post.body.len()
    );
    if let Some(signature) = post.signature {
        let signature = signature.map_or_else(
            || {
                format!(
                    "v0={}",
                    hmac(b"invented", &format!("v0:{ts}:{}", post.body))
                )
            },
            str::to_owned,
        );
        head.push_str(&format!(
            "x-slack-signature: {signature}\r\nx-slack-request-timestamp: {ts}\r\n"
        ));
    }
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.write_all(format!("{head}\r\n{}", post.body).as_bytes())?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head.split(' ').nth(1).unwrap_or_default();
    let content_type = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-type: ")
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "-".to_owned());
    Ok(format!("response {status} {content_type} {body}"))
}

async fn post(port: u16, post: Post<'_>) {
    let (tx, rx) = channel();
    let owned = (
        post.method.to_owned(),
        post.path.to_owned(),
        post.body.to_owned(),
        post.content_type.to_owned(),
        post.signature.map(|s| s.map(str::to_owned)),
        post.age,
    );
    std::thread::spawn(move || {
        let (method, path, body, content_type, signature, age) = owned;
        let answered = send(
            port,
            Post {
                method: &method,
                path: &path,
                body: &body,
                content_type: &content_type,
                signature: signature.as_ref().map(Option::as_deref),
                age,
            },
        );
        let _ = tx.send(answered);
    });
    loop {
        match rx.try_recv() {
            Ok(Ok(line)) => return log(line),
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                return log("refused ECONNREFUSED");
            }
            Ok(Err(e)) => return log(format!("refused {e}")),
            Err(_) => sleep(5.0).await,
        }
    }
}

fn form(pairs: &[(&str, &str)]) -> String {
    // `URLSearchParams`: a space is `+`; letters, digits and `*-._` stay.
    let encode = |s: &str| -> String {
        s.bytes()
            .map(|b| match b {
                b' ' => "+".to_owned(),
                b'*' | b'-' | b'.' | b'_' => char::from(b).to_string(),
                b if b.is_ascii_alphanumeric() => char::from(b).to_string(),
                b => format!("%{b:02X}"),
            })
            .collect()
    };
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

async fn session(steps: &Steps, origin: &str, out: Sender<String>) {
    let ids = Rc::new(Cell::new(0));
    let slack = make(origin, true, None, &ids);
    slack.set_feedback_handler(Some(Rc::new(Feedback)));
    let push = |value: Value| out.send(js(&value)).unwrap();
    let envelope = |kind: &str, id: &str, payload: Value| {
        push(obj([
            ("type", text(kind)),
            ("envelope_id", text(id)),
            ("payload", payload),
            (
                "accepts_response_payload",
                Value::Bool(kind != "events_api"),
            ),
        ]));
    };
    let parsed = |source: &str| json::parse(source).unwrap();
    let event = |id: &str, inner: &str| {
        let payload = format!(r#"{{"type":"event_callback","team_id":"T1","event":{inner}}}"#);
        envelope("events_api", id, parsed(&payload));
    };
    let message = |id: &str, user: &str, body: &str, more: &str| {
        event(
            id,
            &format!(
                r#"{{"type":"message","user":"{user}","team":"T1","channel":"C123","text":"{body}","ts":"1700000100.000200"{more}}}"#
            ),
        );
    };
    let command = |id: &str, body: &str| {
        envelope(
            "slash_commands",
            id,
            obj([
                ("command", text("/strada-ask")),
                ("user_id", text("U1")),
                ("team_id", text("T1")),
                ("channel_id", text("C123")),
                ("trigger_id", text("tr")),
                ("text", text(body)),
                ("response_url", text(&format!("{origin}/respond/{id}"))),
            ]),
        );
    };
    let send_text = |chat: &str, body: &str| {
        let (channel, chat, body) = (slack.clone(), chat.to_owned(), JsString::from(body));
        start(async move { channel.send_text(&chat, &body).await })
    };

    let channel = slack.clone();
    watch("connect", start(async move { channel.connect().await })).await;
    steps.until(|s| s.wire() >= 3).await;
    steps.step("socket connect");

    watch(
        "sendText",
        send_text("C123:1700000000.000100", "hi & <x> ~ * ' () é 😀"),
    )
    .await;
    steps.step("socket send text");

    let channel = slack.clone();
    let asked = start(async move {
        channel
            .request_confirmation(ConfirmationRequest {
                chat_id: "C123".to_owned(),
                user_id: None,
                question: "Go?".into(),
                options: Vec::new(),
                details: None,
            })
            .await
    });
    drop(start(async move { watch("confirm", asked).await }));
    steps.until(|s| s.wire() >= 1).await;
    envelope(
        "interactive",
        "e-click",
        parsed(&format!(
            r#"{{"type":"block_actions","actions":[{{"action_id":"confirm_000000020000_opt0"}}],"channel":{{"id":"C123"}},"user":{{"id":"U1","team_id":"T1"}},"team":{{"id":"T1"}},"message":{{"ts":"1.1"}},"response_url":"{origin}/respond/click"}}"#
        )),
    );
    steps
        .until(|s| s.wire() >= 2 && s.frames() >= 1 && !s.client().is_empty())
        .await;
    steps.step("socket confirmation");

    let handled = |s: &Steps| s.client().iter().any(|l| l.starts_with("handler"));
    message("e-msg", "U1", "<@UBOT> hello", "");
    steps.until(|s| s.frames() >= 1 && handled(s)).await;
    steps.step("socket message");

    message("e-refused", "U9", "x", "");
    steps.until(|s| s.frames() >= 1 && s.wire() >= 1).await;
    steps.step("socket refused message");

    message("e-own", "UBOT", "mine", "");
    message(
        "e-bot",
        "U1",
        "bot",
        r#","subtype":"bot_message","bot_id":"BBOT""#,
    );
    message(
        "e-changed",
        "U1",
        "edited",
        r#","subtype":"message_changed""#,
    );
    steps.until(|s| s.frames() >= 3).await;
    steps.step("socket ignored messages");

    command("e-ask", "what & why");
    steps.until(|s| s.frames() >= 1 && s.wire() >= 1).await;
    steps.step("socket command");

    command("e-empty", "");
    steps.until(|s| s.frames() >= 1).await;
    steps.step("socket command answered in the ack");

    event(
        "e-react",
        r#"{"type":"reaction_added","user":"U1","reaction":"+1","item":{"type":"message","channel":"C123","ts":"1.2"}}"#,
    );
    steps
        .until(|s| s.frames() >= 1 && !s.client().is_empty())
        .await;
    steps.step("socket reaction");

    envelope(
        "interactive",
        "e-view",
        parsed(r#"{"type":"view_submission","view":{},"user":{"id":"U1"},"team":{"id":"T1"}}"#),
    );
    out.send("not json".to_owned()).unwrap();
    sleep(300.0).await;
    steps.step("socket unhandled");

    let upload = |data: &str, name: &str, options: Option<UploadOptions>| {
        let (channel, data) = (slack.clone(), Rc::<[u8]>::from(data.as_bytes()));
        let name = JsString::from(name);
        start(async move { channel.upload_file("C123", data, &name, options).await })
    };
    let options = UploadOptions {
        thread_ts: Some("1700000000.000100".to_owned()),
        initial_comment: Some("see".into()),
        title: Some("T".into()),
    };
    watch("upload", upload("plain words", "a b.txt", Some(options))).await;
    steps.step("upload");
    watch("upload", upload("x", "é.txt", None)).await;
    steps.step("upload bare");

    let plan = |method: &str, reply: Reply| {
        let mut plans = steps.slack.plans.lock().unwrap();
        plans.entry(method.to_owned()).or_default().push_back(reply);
    };
    let mut limited = Reply::json(429, "{}");
    limited
        .headers
        .push(("retry-after".to_owned(), "1".to_owned()));
    plan("chat.postMessage", limited);
    watch("sendText", send_text("C123", "again")).await;
    steps.step("rate limited");

    plan(
        "views.open",
        Reply::json(200, r#"{"ok":false,"error":"expired_trigger_id"}"#),
    );
    let channel = slack.clone();
    let view = parsed(r#"{"type":"modal","blocks":[],"title":{"type":"plain_text","text":"a b"}}"#);
    watch(
        "modal",
        start(async move { channel.open_modal("tr", view).await }),
    )
    .await;
    steps.step("platform error");

    out.send(r#"{"type":"disconnect","reason":"refresh_requested"}"#.to_owned())
        .unwrap();
    steps
        .until(|s| s.slack.connections.load(Ordering::SeqCst) >= 2 && s.wire() >= 1)
        .await;
    steps.step("socket reconnect");

    let channel = slack.clone();
    watch(
        "disconnect",
        start(async move { channel.disconnect().await }),
    )
    .await;
    steps.until(|s| s.frames() >= 1).await;
    steps.step("socket disconnect");

    http(steps, origin, &ids).await;
}

async fn http(steps: &Steps, origin: &str, ids: &Rc<Cell<u32>>) {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let web = make(origin, false, Some(port), ids);
    let channel = web.clone();
    watch("connect", start(async move { channel.connect().await })).await;
    steps.until(|s| s.wire() >= 2).await;
    steps.step("http connect");

    let verification = r#"{"type":"url_verification","challenge":"abc & <d>"}"#;
    let events = "/slack/events";
    let good = request(events, verification);
    let form_type = "application/x-www-form-urlencoded";
    for one in [
        good,
        request("/slack/events?x=1", verification),
        request("/slack/events/", verification),
        request("/other", verification),
        Post {
            method: "PUT",
            ..good
        },
        Post {
            signature: None,
            ..good
        },
        Post {
            signature: Some(Some("v0=00")),
            ..good
        },
        Post { age: 299, ..good },
        Post { age: 302, ..good },
        Post { age: -600, ..good },
        request(events, "{not json"),
        Post {
            content_type: form_type,
            signature: None,
            ..request(events, "ssl_check=1&token=t")
        },
        request(events, r#"{"ssl_check":1}"#),
    ] {
        post(port, one).await;
    }
    steps.step("http verification");

    let posted = async |body: String| {
        post(
            port,
            Post {
                content_type: form_type,
                ..request(events, &body)
            },
        )
        .await;
    };
    for (body, at) in [("", "h1"), ("q +é", "h2")] {
        let url = format!("{origin}/respond/{at}");
        posted(form(&[
            ("command", "/strada-ask"),
            ("user_id", "U1"),
            ("team_id", "T1"),
            ("channel_id", "C123"),
            ("text", body),
            ("response_url", &url),
        ]))
        .await;
    }
    steps.until(|s| s.wire() >= 1).await;
    steps.step("http commands");

    post(
        port,
        request(
            events,
            r#"{"type":"event_callback","team_id":"T1","event":{"type":"message","user":"U1","team":"T1","channel":"C123","text":"over http","ts":"1700000100.000200"}}"#,
        ),
    )
    .await;
    steps
        .until(|s| s.client().iter().any(|l| l.starts_with("handler")))
        .await;
    steps.step("http event");

    let channel = web.clone();
    drop(start(async move {
        let asked = channel
            .request_confirmation(ConfirmationRequest {
                chat_id: "C123".to_owned(),
                user_id: None,
                question: "Go?".into(),
                options: Vec::new(),
                details: None,
            })
            .await;
        match asked {
            Ok(v) => log(format!("confirm ok {}", v.to_string_lossy())),
            Err(e) => log(format!("confirm err {e}")),
        }
    }));
    steps.until(|s| s.wire() >= 1).await;
    let click = format!(
        r#"{{"type":"block_actions","actions":[{{"action_id":"confirm_0000000{}0000_opt1"}}],"channel":{{"id":"C123"}},"user":{{"id":"U1","team_id":"T1"}},"message":{{"ts":"1.1"}}}}"#,
        ids.get()
    );
    posted(form(&[("payload", &click)])).await;
    steps
        .until(|s| s.wire() >= 2 && s.client().len() >= 2)
        .await;
    steps.step("http confirmation");

    let view = r#"{"type":"view_submission","view":{},"user":{"id":"U1"},"team":{"id":"T1"}}"#;
    posted(form(&[("payload", view)])).await;
    steps.step("http unhandled");

    let channel = web.clone();
    watch(
        "disconnect",
        start(async move { channel.disconnect().await }),
    )
    .await;
    post(port, good).await;
    steps.step("http disconnect");
}

fn run_session() -> HashMap<String, Value> {
    let slack = Arc::new(Slack::default());
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let socket_url = format!("ws://{}/link", socket.local_addr().unwrap());
    let (out, outgoing) = channel();
    {
        let slack = slack.clone();
        std::thread::spawn(move || serve_socket(socket, slack, outgoing));
    }
    // The sink's address is in what it answers, so the responder is set once it listens.
    let sink = Sink::start(Box::new(|_| None)).unwrap();
    let origin = sink.origin();
    {
        let (slack, origin) = (slack.clone(), origin.clone());
        let mut posted = 0;
        sink.reset(Box::new(move |request| {
            slack.wire.lock().unwrap().push(recorded(request, &origin));
            Some(answer(&slack, request, &origin, &socket_url, &mut posted))
        }));
    }
    let done = Rc::new(RefCell::new(HashMap::new()));
    let kept = done.clone();
    sb_rt::run(async move {
        reset_events();
        let steps = Steps {
            slack,
            seen: Cell::new(0),
            done: RefCell::default(),
        };
        session(&steps, &origin, out).await;
        *kept.borrow_mut() = steps.done.take();
    })
    .unwrap();
    done.take()
}

#[test]
fn the_wire_is_the_originals() {
    init_logger();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-channels/W3-CH3");
    let mut got = run_session();
    assert_replay(&folder.join("frames.json"), |case: &Case| {
        Outcome::Ok(got.remove(&case.name).unwrap_or(Value::Null))
    });
}
