//! Channel frames against a fake Discord on loopback: the port over twilight must ask what
//! `fixtures/sb-channels/W3-CH2/wire.mjs` saw the original ask over `discord.js`. Each test plays
//! one `<name>.steps.json` and expects `<name>.json`.

// The slices are cut at places `find` gave.
#![allow(clippy::unwrap_used, clippy::string_slice)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::convert::Infallible;
use std::future::IntoFuture as _;
use std::rc::Rc;

use bytes::Bytes;
use futures_util::future::{Either, select};
use futures_util::{SinkExt as _, StreamExt as _};
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use sb_channels::channels::discord::bot::{DiscordChannel, DiscordDeps, DiscordOptions};
use sb_channels::channels::discord::commands::get_default_slash_commands;
use sb_channels::channels::discord::twilight::{HELLO_WAIT_MS, set_hello_wait};
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelSender, IChannelStreaming,
    SendMarkdownOptions,
};
use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType, ResponseAttribution, ResponseFeedbackPort,
};
use sb_js::JsString;
use sb_rt::{Hooks, Task, Thrown, detach, sleep, start};
use sb_security::security::auth::{AuthManager, AuthOptions};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

const BOT: &str = "1000";

#[derive(Default)]
struct Fake {
    script: Value,
    /// What a script has some requests answered with: `[request, status, body, times]`.
    answers: RefCell<Vec<Value>>,
    /// What the gateway does with each identify, in turn.
    identifies: RefCell<VecDeque<Value>>,
    /// The first upgrades a script has refused, by their status; 0 gets no answer.
    refused: RefCell<VecDeque<u16>>,
    last_interaction: Cell<u64>,
    socket: RefCell<Option<UnboundedSender<Down>>>,
    /// Upgrades taken so far.
    connections: Cell<u64>,
    exact_codes: Cell<bool>,
    gateway_url: RefCell<String>,
    sequence: Cell<u64>,
    message_id: Cell<u64>,
    last_sent: RefCell<Value>,
    failures: RefCell<HashMap<String, Vec<u16>>>,
}

type Heard = Rc<Fake>;

enum Down {
    Frame(Message),
    Drop,
    /// Ends the connection with a reset.
    Reset,
    /// Bytes that are no frame.
    Raw(&'static [u8]),
}

fn thrown(error: impl std::fmt::Display) -> Thrown {
    Thrown(error.to_string())
}

/// Ids that are random, made the same on every run.
fn masked(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find("confirm_") {
        let (head, tail) = rest.split_at(at + sb_js::len16("confirm_"));
        out.push_str(head);
        let hex = tail.chars().take_while(char::is_ascii_hexdigit).count();
        if hex == 12 {
            out.push_str("<id>");
        }
        rest = &tail[if hex == 12 { 12 } else { 0 }..];
    }
    out.push_str(rest);
    let out = blanked(&out, "\"timestamp\":\"", "<time>");
    let out = match out.split_once("resets at ") {
        Some((head, _)) => format!("{head}resets at <time>"),
        None => out,
    };
    // The latency is that of a heartbeat sent at a random moment, if one has been by then.
    blanked(&out, "\"name\":\"Latency\",\"value\":\"", "<ms>")
}

/// The text after each `lead`, up to the next quote, replaced.
fn blanked(line: &str, lead: &str, with: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find(lead) {
        let (head, tail) = rest.split_at(at + sb_js::len16(lead));
        out.push_str(head);
        out.push_str(with);
        rest = &tail[tail.find('"').unwrap_or(0)..];
    }
    out.push_str(rest);
    out
}

impl Fake {
    fn log(&self, line: impl AsRef<str>) {
        common::log(masked(line.as_ref()));
    }

    /// What has been written, with the channel's log lines where the script asks for them.
    fn lines(&self) -> Vec<String> {
        let mut lines = common::events();
        if self.script["logs"] != true {
            lines.retain(|line| !line.starts_with("log "));
        }
        lines
    }

    fn send(&self, message: Message) {
        let socket = self.socket.borrow();
        // A connection that has ended takes no more.
        let _ = socket.as_ref().unwrap().send(Down::Frame(message));
    }

    /// Ends the connection without a close.
    fn drop_connection(&self) {
        let _ = self.socket.borrow().as_ref().unwrap().send(Down::Drop);
    }

    fn dispatch(&self, name: &str, data: Value) {
        self.sequence.set(self.sequence.get() + 1);
        let frame = json!({ "op": 0, "s": self.sequence.get(), "t": name, "d": data });
        self.send(Message::text(frame.to_string()));
    }
}

fn user(id: &str, bot: bool) -> Value {
    json!({ "id": id, "username": format!("u{id}"), "discriminator": "0", "avatar": null, "bot": bot })
}

fn bot_user() -> Value {
    json!({ "id": BOT, "username": "brain", "discriminator": "0", "avatar": null, "bot": true,
            "mfa_enabled": false })
}

fn member(id: &str, roles: &Value, bot: bool) -> Value {
    json!({ "user": user(id, bot), "roles": roles, "joined_at": "2026-01-01T00:00:00+00:00",
            "deaf": false, "mute": false, "flags": 0, "permissions": "0" })
}

fn text_channel(id: &str) -> Value {
    json!({ "id": id, "type": 0, "guild_id": "900", "name": format!("room{id}"), "position": 0,
            "permission_overwrites": [] })
}

fn channel(id: &str) -> Option<Value> {
    Some(match id {
        "100" | "996" | "997" | "998" => text_channel(id),
        "101" => json!({ "id": "101", "type": 4, "guild_id": "900", "name": "cat", "position": 0,
                         "permission_overwrites": [] }),
        "300" | "301" => {
            let mut other = text_channel(id);
            other["guild_id"] = json!(if id == "300" { "910" } else { "920" });
            other
        }
        "200" => json!({ "id": "200", "type": 1, "recipients": [user("77", false)] }),
        _ => return None,
    })
}

fn guild() -> Value {
    let rooms = ["100", "101", "996", "997", "998"].map(|id| channel(id).unwrap());
    let role = |id: &str, name: &str| {
        json!({ "id": id, "name": name, "color": 0, "hoist": false, "position": 0,
                "permissions": "0", "managed": false, "mentionable": false, "flags": 0 })
    };
    json!({
        "id": "900", "name": "g", "unavailable": false,
        "roles": [role("900", "@everyone"), role("901", "dev")],
        "members": [member(BOT, &json!([]), true)],
        "channels": rooms,
        "threads": [],
    })
}

fn message(id: &str, channel: &str, content: &str) -> Value {
    json!({
        "id": id, "channel_id": channel, "content": content, "author": bot_user(),
        "timestamp": "2026-01-01T00:00:00+00:00", "edited_timestamp": null, "tts": false,
        "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
        "embeds": [], "pinned": false, "type": 0,
    })
}

fn answer_with(status: u16, body: Option<Value>) -> Response<Full<Bytes>> {
    let text = body.as_ref().map(Value::to_string).unwrap_or_default();
    let mut response = Response::builder().status(status);
    if body.is_some() {
        response = response.header("content-type", "application/json");
    }
    response.body(Full::new(Bytes::from(text))).unwrap()
}

fn route(fake: &Fake, method: &str, path: &str, body: &Value) -> Response<Full<Bytes>> {
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let content = body["content"].as_str().unwrap_or_default();
    match parts.as_slice() {
        ["gateway", "bot"] => answer_with(
            200,
            Some(json!({
                "url": *fake.gateway_url.borrow(), "shards": 1,
                "session_start_limit": { "total": 1000,
                                         "remaining": fake.script["remaining"].as_u64().unwrap_or(999), "reset_after": 0,
                                         "max_concurrency": 1 },
            })),
        ),
        _ if method == "PUT" => answer_with(200, Some(json!([]))),
        ["channels", id] => match channel(id) {
            Some(found) => answer_with(200, Some(found)),
            None => answer_with(
                404,
                Some(json!({ "message": "Unknown Channel", "code": 10003 })),
            ),
        },
        ["channels", "998", "messages", ..] => answer_with(
            403,
            Some(json!({ "message": "Missing Access", "code": 50001 })),
        ),
        ["channels", id, "messages", one @ ..] => {
            let failure = fake.failures.borrow_mut().get_mut(*id).and_then(Vec::pop);
            match failure {
                Some(429) => {
                    let mut response = answer_with(
                        429,
                        Some(json!({ "message": "You are being rate limited.",
                                     "retry_after": 0.2, "global": false })),
                    );
                    let headers = response.headers_mut();
                    for (name, value) in [
                        ("retry-after", "1".to_owned()),
                        ("x-ratelimit-limit", "5".to_owned()),
                        ("x-ratelimit-remaining", "0".to_owned()),
                        ("x-ratelimit-reset-after", "0.2".to_owned()),
                        ("x-ratelimit-bucket", format!("b{id}")),
                        ("x-ratelimit-scope", "user".to_owned()),
                    ] {
                        headers.insert(name, value.parse().unwrap());
                    }
                    response
                }
                Some(_) => answer_with(
                    500,
                    Some(json!({ "message": "Internal Server Error", "code": 0 })),
                ),
                None if method == "GET" => {
                    answer_with(200, Some(message(one.first().unwrap(), id, "old")))
                }
                None => {
                    let made = match one.first() {
                        Some(made) => (*made).to_owned(),
                        None => {
                            fake.message_id.set(fake.message_id.get() + 1);
                            fake.message_id.get().to_string()
                        }
                    };
                    if body["components"].as_array().is_some_and(|c| !c.is_empty()) {
                        *fake.last_sent.borrow_mut() = json!({
                            "id": made, "channel": id, "components": body["components"],
                        });
                    }
                    answer_with(200, Some(message(&made, id, content)))
                }
            }
        }
        ["channels", _, "typing"] | ["interactions", ..] => answer_with(204, None),
        ["channels", parent, "threads"] => answer_with(
            201,
            Some(json!({
                "id": "6000", "type": 11, "guild_id": "900", "parent_id": parent,
                "name": body["name"], "owner_id": BOT,
            })),
        ),
        ["webhooks", ..] => answer_with(200, Some(message("8000", "100", content))),
        ["guilds", "900", "members", id] => {
            answer_with(200, Some(member(id, &json!(["901"]), false)))
        }
        _ => answer_with(404, Some(json!({ "message": "404: Not Found", "code": 0 }))),
    }
}

async fn answer(
    request: Request<Incoming>,
    fake: Heard,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let method = request.method().to_string();
    let path = request.uri().path().replace("/api/v10", "");
    let query = request.uri().query().map(|q| format!("?{q}"));
    let query = query.unwrap_or_default();
    let open = if request.headers().contains_key("authorization") {
        ""
    } else {
        " (no token)"
    };
    // The commands are registered with a `REST` of their own, which names no discord.js.
    let library = "DiscordBot (https://discord.js.org, 2.6.3)";
    let agent = match path.ends_with("/commands") {
        true => library.to_owned(),
        false => format!("{library} discord.js/14.27.0"),
    };
    let told = request.headers().get("user-agent");
    if told.and_then(|v| v.to_str().ok()) != Some(&*agent) {
        fake.log(format!("{method} {path} as {told:?}"));
    }
    let body = request.into_body().collect().await;
    let body = body.map(|b| b.to_bytes()).unwrap_or_default();
    let body = String::from_utf8_lossy(&body).into_owned();
    let space = if body.is_empty() { "" } else { " " };
    fake.log(format!("{method} {path}{query}{open}{space}{body}"));
    let asked = format!("{method} {path}");
    let given = {
        let mut answers = fake.answers.borrow_mut();
        let left = |a: &Value| a[0] == *asked && a[3] != 0;
        answers.iter_mut().find(|a| left(a)).map(|answer| {
            answer[3] = json!(answer[3].as_u64().unwrap() - 1);
            answer.clone()
        })
    };
    if let Some(given) = given {
        let status = given[1].as_u64().unwrap() as u16;
        return Ok(answer_with(status, Some(given[2].clone())));
    }
    let body = serde_json::from_str(&body).unwrap_or(Value::Null);
    Ok(route(&fake, &method, &path, &body))
}

async fn rest(listener: TcpListener, fake: Heard) -> Result<(), Thrown> {
    loop {
        let (stream, _) = listener.accept().await.map_err(thrown)?;
        let fake = fake.clone();
        let service = service_fn(move |request| answer(request, fake.clone()));
        detach("rest connection", async move {
            // The client may drop a connection it kept.
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await;
            Ok(())
        });
    }
}

/// The first line of a request, whose upgrade is not to be answered as such.
async fn refuse(mut stream: TcpStream, status: u16) {
    if status == 0 {
        // The other side gives up.
        let _ = stream.read_to_end(&mut Vec::new()).await;
        return;
    }
    let mut asked = [0; 4096];
    let _ = stream.read(&mut asked).await;
    let line =
        format!("HTTP/1.1 {status} Refused\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let _ = stream.write_all(line.as_bytes()).await;
}

async fn gateway(listener: TcpListener, fake: Heard) -> Result<(), Thrown> {
    loop {
        let (stream, _) = listener.accept().await.map_err(thrown)?;
        // As `ws` does: a frame does not wait for the last one's acknowledgement.
        stream.set_nodelay(true).map_err(thrown)?;
        let refused = fake.refused.borrow_mut().pop_front();
        if let Some(status) = refused {
            detach("gateway refusal", async move {
                refuse(stream, status).await;
                Ok(())
            });
            continue;
        }
        // The same connection, for what goes past the websocket.
        let stream = stream.into_std().map_err(thrown)?;
        let bare = stream.try_clone().map_err(thrown)?;
        let bare = TcpStream::from_std(bare).map_err(thrown)?;
        let stream = TcpStream::from_std(stream).map_err(thrown)?;
        // A connection that is given up before its upgrade is none.
        let Ok(socket) = tokio_tungstenite::accept_async(stream).await else {
            continue;
        };
        let (mut sink, mut frames) = socket.split();
        let (sender, mut outgoing) = unbounded_channel::<Down>();
        let end = sender.clone();
        *fake.socket.borrow_mut() = Some(sender);
        let dropped: Task<()> = Task::pending();
        let drop_it = dropped.clone();
        detach("gateway writer", async move {
            while let Some(down) = outgoing.recv().await {
                match down {
                    Down::Frame(message) => {
                        if sink.send(message).await.is_err() {
                            break;
                        }
                    }
                    Down::Raw(bytes) => {
                        bare.writable().await.map_err(thrown)?;
                        bare.try_write(bytes).map_err(thrown)?;
                    }
                    Down::Reset => {
                        bare.set_zero_linger().map_err(thrown)?;
                        drop_it.settle(());
                        break;
                    }
                    Down::Drop => {
                        drop_it.settle(());
                        break;
                    }
                }
            }
            Ok(())
        });
        // A script may name connections, counted from 0, that are told no hello or have no
        // heartbeat answered.
        let at = fake.connections.replace(fake.connections.get() + 1);
        let named = |key: &str| {
            let list = fake.script[key].as_array();
            list.is_some_and(|list| list.iter().any(|n| n.as_u64() == Some(at)))
        };
        if named("mute") {
            fake.log("no hello");
        } else {
            let interval = fake.script["heartbeat"].as_u64().unwrap_or(45_000);
            fake.send(Message::text(
                json!({ "op": 10, "d": { "heartbeat_interval": interval } }).to_string(),
            ));
        }
        let acks = !named("noAck");
        let fake = fake.clone();
        detach("gateway reader", async move {
            let mut dropped = Box::pin(dropped.into_future());
            let closes = fake.script["closes"] != false;
            loop {
                let frame = match select(frames.next(), dropped.as_mut()).await {
                    Either::Left((Some(Ok(frame)), _)) => frame,
                    _ => break,
                };
                if let Message::Close(close) = &frame {
                    if let Some(close) = close
                        && closes
                    {
                        let mut code = u16::from(close.code);
                        if code == 4200 && !fake.exact_codes.get() {
                            code = 4000;
                        }
                        fake.log(format!("closed {code}"));
                    }
                    continue;
                }
                heard_frame(&fake, &frame, acks);
            }
            // The writer may have ended before.
            let _ = end.send(Down::Drop);
            Ok(())
        });
    }
}

fn heard_frame(fake: &Heard, frame: &Message, acks: bool) {
    let Ok(text) = frame.to_text() else { return };
    let Ok(payload) = serde_json::from_str::<Value>(text) else {
        return;
    };
    match payload["op"].as_u64() {
        Some(1) if acks => fake.send(Message::text(json!({ "op": 11, "d": null }).to_string())),
        Some(2) => {
            fake.log(format!("identify {}", payload["d"]["intents"]));
            let plan = fake.identifies.borrow_mut().pop_front().unwrap_or_default();
            if let Some(code) = plan["close"].as_u64() {
                return fake.send(close(code));
            }
            if plan["silent"] == true {
                return;
            }
            let url = match plan["resumeAt"].as_str() {
                Some(url) => url.to_owned(),
                None => fake.gateway_url.borrow().clone(),
            };
            let guilds = plan["guilds"].as_array().cloned();
            let guilds = guilds.unwrap_or_else(|| vec![json!("900")]);
            let guilds = guilds
                .iter()
                .map(|id| json!({ "id": id, "unavailable": true }));
            fake.dispatch(
                "READY",
                json!({
                    "v": 10, "user": bot_user(), "guilds": guilds.collect::<Vec<_>>(),
                    "session_id": "session", "resume_gateway_url": url,
                    "application": { "id": BOT, "flags": 0 },
                }),
            );
            // By itself, so that it comes in a read of its own; or in the same read as READY.
            if fake.script["together"] == true {
                return fake.dispatch("GUILD_CREATE", guild());
            }
            let fake = fake.clone();
            detach("guild", async move {
                sleep(100.0).await;
                fake.dispatch("GUILD_CREATE", guild());
                Ok(())
            });
        }
        Some(6) => {
            let session = payload["d"]["session_id"].as_str().unwrap_or_default();
            fake.log(format!("resume {session}"));
            fake.dispatch("RESUMED", json!({}));
        }
        _ => {}
    }
}

fn close(code: u64) -> Message {
    Message::Close(Some(CloseFrame {
        code: (code as u16).into(),
        reason: "".into(),
    }))
}

/// Until nothing has been written for a while.
async fn quiet(fake: &Fake) {
    let mut seen = usize::MAX;
    for _ in 0..100 {
        if seen == fake.lines().len() {
            break;
        }
        seen = fake.lines().len();
        sleep(400.0).await;
    }
}

struct Feedback(Heard);

impl ResponseFeedbackPort for Feedback {
    fn record_response(&self, chat_id: &str, message_ref: &str, attribution: ResponseAttribution) {
        let run = attribution.run_id.unwrap_or_default();
        self.0.log(format!("record {chat_id} {message_ref} {run}"));
    }

    fn react(
        &self,
        r#type: ReactionType,
        target: ReactionTarget,
        user_id: Option<&str>,
        source: ReactionSource,
    ) -> bool {
        let r#type = match r#type {
            ReactionType::ThumbsUp => "thumbs_up",
            ReactionType::ThumbsDown => "thumbs_down",
        };
        let source = match source {
            ReactionSource::Reaction => "reaction",
            ReactionSource::Button => "button",
        };
        self.0.log(format!(
            "react {type} {{\"chatId\":\"{}\",\"messageRef\":\"{}\"}} {} {source}",
            target.chat_id,
            target.message_ref.unwrap_or_default(),
            user_id.unwrap_or_default(),
        ));
        true
    }
}

/// `${name} ok ${JSON.stringify(value)}`.
fn done<T>(
    fake: &Fake,
    name: &str,
    result: Result<T, sb_contracts::AppError>,
    shown: fn(T) -> String,
) {
    let line = match result {
        Ok(value) => format!("{name} ok {}", shown(value)),
        Err(error) => format!("{name} failed {}", error.message),
    };
    fake.log(line.trim());
}

fn nothing(_: ()) -> String {
    String::new()
}

fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

async fn step(fake: &Heard, bot: &DiscordChannel, step: &Value) {
    let kind = step[0].as_str().unwrap();
    let a = |i: usize| step[i].as_str().unwrap().to_owned();
    let units = |i: usize| JsString::from(step[i].as_str().unwrap());
    let interact = |extra: Value| {
        fake.last_interaction.set(fake.last_interaction.get() + 1);
        let mut data = json!({
            "id": fake.last_interaction.get().to_string(), "channel": text_channel("100"), "application_id": BOT, "token": "itok",
            "version": 1, "channel_id": "100", "guild_id": "900",
            "member": member("77", &json!(["901"]), false),
        });
        for (key, value) in extra.as_object().unwrap() {
            data[key] = value.clone();
        }
        fake.dispatch("INTERACTION_CREATE", data);
    };
    match kind {
        "connect" => done(fake, "connect", bot.connect().await, nothing),
        "disconnect" => done(fake, "disconnect", bot.disconnect().await, nothing),
        "connecting" | "disconnecting" => {
            let (bot, fake) = (bot.clone(), fake.clone());
            let connects = kind == "connecting";
            let _ = start(async move {
                if connects {
                    done(&fake, "connect", bot.connect().await, nothing);
                } else {
                    done(&fake, "disconnect", bot.disconnect().await, nothing);
                }
            });
        }
        "dispatch" => fake.dispatch(&a(1), step[2].clone()),
        "frame" => fake.send(Message::text(step[1].to_string())),
        "answer" => {
            let answer = Value::from(step.as_array().unwrap()[1..].to_vec());
            fake.answers.borrow_mut().push(answer);
        }
        "health" => fake.log(format!("health {}", bot.is_healthy())),
        // A third member is what the port waits, where the recording had to wait out the library.
        "wait" => sleep(step[2].as_f64().or(step[1].as_f64()).unwrap()).await,
        "drop" | "dropping" => {
            fake.drop_connection();
            sleep(if kind == "drop" { 6000.0 } else { 30.0 }).await;
        }
        "reset" | "broken" => {
            let down = if kind == "reset" {
                Down::Reset
            } else {
                Down::Raw(&[0xff, 0x00])
            };
            let _ = fake.socket.borrow().as_ref().unwrap().send(down);
            sleep(6000.0).await;
        }
        "close" => {
            fake.send(close(step[1].as_u64().unwrap()));
            sleep(6000.0).await;
        }
        "sendText" => done(fake, kind, bot.send_text(&a(1), &units(2)).await, nothing),
        "sendMarkdown" => {
            let options = SendMarkdownOptions {
                response_attribution: Some(ResponseAttribution {
                    instinct_ids: Vec::new(),
                    warned_rules: Vec::new(),
                    run_id: Some("run1".to_owned()),
                    requester_user_id: None,
                }),
            };
            let sent = bot.send_markdown(&a(1), &units(2), Some(options)).await;
            done(fake, kind, sent, nothing);
        }
        "typing" => done(fake, kind, bot.send_typing_indicator(&a(1)).await, nothing),
        "createThread" => {
            let made = bot.create_thread(&a(1), &units(2), None).await;
            done(fake, kind, made, |id| quoted(&id));
        }
        "stream" => {
            let chat = a(1);
            let id = bot.start_streaming_message(&chat).await.unwrap().unwrap();
            bot.update_streaming_message(&chat, &id, &units(2))
                .await
                .unwrap();
            sleep(1200.0).await;
            bot.update_streaming_message(&chat, &id, &units(3))
                .await
                .unwrap();
            sleep(1200.0).await;
            let text = units(4);
            let ended = bot.finalize_streaming_message(&chat, &id, &text).await;
            done(fake, kind, ended, nothing);
        }
        "message" => {
            let m = &step[1];
            let author = m["author"].as_str().unwrap();
            let is_bot = m["bot"].as_bool().unwrap_or(false);
            let text = |key: &str| m[key].as_str().unwrap_or_default().to_owned();
            let mut data = message(&text("id"), &text("channel_id"), &text("content"));
            data["author"] = user(author, is_bot);
            if !m["guild_id"].is_null() {
                let mut joined = member(author, &m["roles"], false);
                joined.as_object_mut().unwrap().remove("user");
                data["guild_id"] = m["guild_id"].clone();
                data["member"] = joined;
            }
            fake.dispatch("MESSAGE_CREATE", data);
        }
        "confirm" => {
            let request = ConfirmationRequest {
                chat_id: a(1),
                question: units(2),
                options: step[3]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| JsString::from(v.as_str().unwrap()))
                    .collect(),
                details: None,
                user_id: Some("77".to_owned()),
            };
            let (bot, fake) = (bot.clone(), fake.clone());
            let _ = start(async move {
                let answered = bot.request_confirmation(request).await;
                done(&fake, "confirm", answered, |a| quoted(&a.to_string_lossy()));
            });
        }
        "click" => {
            let sent = fake.last_sent.borrow().clone();
            let button = &sent["components"][0]["components"][step[3].as_u64().unwrap() as usize];
            let mut held = message(sent["id"].as_str().unwrap(), &a(1), "");
            held["components"] = sent["components"].clone();
            interact(json!({
                "type": 3,
                "data": { "custom_id": button["custom_id"], "component_type": 2 },
                "member": member(&a(2), &json!(["901"]), false),
                "message": held,
            }));
        }
        "command" => interact(json!({
            "type": 2,
            "data": { "id": "4", "name": a(1), "type": 1, "options": step[2] },
        })),
        "react" => {
            fake.dispatch(
                "MESSAGE_REACTION_ADD",
                json!({
                    "user_id": a(3), "channel_id": "100", "message_id": a(1), "guild_id": "900",
                    "member": member(&a(3), &json!(["901"]), false),
                    "emoji": { "id": null, "name": a(2) }, "burst": false, "type": 0,
                }),
            );
        }
        "resume" => {
            fake.send(close(4000));
            sleep(6000.0).await;
        }
        other => panic!("no step {other}"),
    }
}

fn spine(run: impl std::future::Future<Output = ()> + 'static) {
    let hooks = Hooks {
        rejection: Box::new(|_, thrown| panic!("unhandled {}", thrown.0)),
        uncaught: Box::new(|thrown| panic!("uncaught {}", thrown.0)),
    };
    sb_rt::run_with(hooks, run).unwrap();
}

/// Plays a script in a process of its own: the logger, whose lines count, is the process's.
/// The frames go over real sockets, so on a busy machine an answer can come after a line that
/// it precedes by a few milliseconds. Every line must be the original's in one of five runs.
fn same(test: &str, name: &str) {
    const PLAYS: &str = "SB_WIRE_SCRIPT";
    if std::env::var(PLAYS).is_ok_and(|playing| playing == name) {
        return play(name);
    }
    let mut said = String::new();
    for _ in 0..5 {
        let played = std::process::Command::new(std::env::current_exe().unwrap())
            .args([test, "--exact", "--nocapture"])
            .env(PLAYS, name)
            .output()
            .unwrap();
        if played.status.success() {
            return;
        }
        said = format!(
            "{}{}",
            String::from_utf8_lossy(&played.stdout),
            String::from_utf8_lossy(&played.stderr)
        );
    }
    panic!("five runs differ from the original, the last one:\n{said}");
}

macro_rules! scripts {
    ($($test:ident $name:literal)*) => {
        $(#[test]
        fn $test() {
            same(stringify!($test), $name);
        })*
    };
}

scripts! {
    the_frames_of_a_session_are_those_of_the_original "wire"
    a_connection_ends_and_comes_back "session"
    a_session_is_invalid_and_may_be_resumed "invalid"
    a_login_is_refused "login"
    a_gateway_refuses_the_connection "refused"
    no_sessions_are_left "sessions"
    a_client_logs_in_again_after_destroy "relogin"
    disconnect_before_the_gateway_answers "midconnect"
    disconnect_before_ready "midlogin"
    disconnect_between_two_connections "backoff"
    ready_does_not_come "timeout"
    a_hello_does_not_come "../F1-DIFF/hello"
    a_hello_does_not_come_before_a_resume "../F1-DIFF/hello-on-resume"
    disconnect_before_the_hello "../F1-DIFF/hello-destroy"
    told_to_reconnect_the_close_code_says_resume "../F1-DIFF/reconnect"
    a_heartbeat_without_an_answer_is_resumed "../F1-DIFF/zombie"
    a_close_with_the_library_s_own_code_is_noticed_by_the_heartbeat "../F1-DIFF/close-4200"
    a_reset_connection_is_resumed "../F1-DIFF/reset"
    a_broken_frame_closes_the_connection "../F1-DIFF/broken"
    a_guild_does_not_come "guilds"
    a_guild_comes_with_ready "together"
    what_is_kept_of_the_dispatches "cache"
    a_direct_channel_is_asked_for_until_its_last_message_is_known "echo"
    what_a_failed_request_says "errors"
}

/// How long the plays of the F1 recordings wait for a hello.
const HELLO_MS: f64 = 7000.0;

fn play(name: &str) {
    let folder = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-channels/W3-CH2"
    );
    let read = |name: &str| -> Value {
        let text = sb_replay::read_to_string(format!("{folder}/{name}")).unwrap();
        serde_json::from_str(&text).unwrap()
    };
    let script = read(&format!("{name}.steps.json"));
    let expected: Vec<String> = serde_json::from_value(read(&format!("{name}.json"))).unwrap();

    let numbers = |v: &Value| -> VecDeque<u16> {
        let list = v.as_array().into_iter().flatten();
        list.map(|n| n.as_u64().unwrap() as u16).collect()
    };
    let fake: Heard = Rc::new(Fake {
        identifies: RefCell::new(
            script["identify"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into(),
        ),
        refused: RefCell::new(numbers(&script["refuse"])),
        script: script.clone(),
        ..Fake::default()
    });
    fake.last_interaction.set(3000);
    fake.message_id.set(7000);
    fake.exact_codes.set(name.starts_with("../F1-DIFF/"));
    // The library waits a minute for a hello; here it is not waited out.
    if name.starts_with("../F1-DIFF/") {
        set_hello_wait(HELLO_MS);
    }
    for (id, status) in [("997", 429), ("996", 500)] {
        fake.failures
            .borrow_mut()
            .insert(id.to_owned(), vec![status]);
    }
    common::reset_events();
    let heard = fake.clone();
    spine(async move {
        let gateway_at = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let rest_at = TcpListener::bind("127.0.0.1:0").await.unwrap();
        *fake.gateway_url.borrow_mut() = format!("ws://{}", gateway_at.local_addr().unwrap());
        let host = rest_at.local_addr().unwrap().to_string();
        detach("gateway fake", gateway(gateway_at, fake.clone()));
        detach("rest fake", rest(rest_at, fake.clone()));

        let auth = AuthManager::new(
            &[],
            AuthOptions {
                allowed_discord_ids: HashSet::from(["77".to_owned()]),
                allowed_discord_roles: HashSet::from(["901".to_owned()]),
            },
        );
        let options = DiscordOptions {
            guild_id: script["guildId"].as_str().map(str::to_owned),
            slash_commands: get_default_slash_commands(),
        };
        let bot = DiscordChannel::new("tok", auth, options, DiscordDeps::process(Some(host)));
        let incoming = fake.clone();
        bot.on_message(Rc::new(move |m| {
            incoming.log(format!(
                "incoming {} {} {} {}",
                m.chat_id,
                m.user_id,
                quoted(&m.text.to_string_lossy()),
                m.reply_to.unwrap_or_default()
            ));
            Box::pin(async { Ok(()) })
        }));
        bot.set_feedback_handler(Some(Rc::new(Feedback(fake.clone()))));

        for one in script["steps"].as_array().unwrap() {
            let named = one[1].as_str().unwrap_or_default();
            fake.log(format!("> {} {named}", one[0].as_str().unwrap()).trim());
            step(&fake, &bot, one).await;
            // The next step comes while the client waits to connect again.
            if one[0] != "dropping" {
                quiet(&fake).await;
            }
        }
    });

    let lines = heard.lines();
    let shown = lines.join("\n");
    for (i, (got, want)) in lines.iter().zip(&expected).enumerate() {
        assert_eq!(got, want, "line {i}\n{shown}");
    }
    assert_eq!(lines.len(), expected.len(), "{shown}");
}

#[test]
fn a_hello_is_waited_for_as_long_as_the_library_waits() {
    // `helloTimeout` of `@discordjs/ws`, 60 s.
    assert_eq!(HELLO_WAIT_MS.to_bits(), 60_000f64.to_bits());
}
