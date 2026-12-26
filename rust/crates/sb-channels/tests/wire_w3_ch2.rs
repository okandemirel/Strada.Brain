//! Channel frames against a fake Discord on loopback: the port over twilight must ask what
//! `fixtures/sb-channels/W3-CH2/wire.mjs` saw the original ask over `discord.js`.

// The slices are cut at places `find` gave.
#![allow(clippy::unwrap_used, clippy::string_slice)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::rc::Rc;

use bytes::Bytes;
use futures_util::{SinkExt as _, StreamExt as _};
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use sb_channels::channels::discord::bot::{DiscordChannel, DiscordDeps, DiscordOptions};
use sb_channels::channels::discord::commands::get_default_slash_commands;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelSender, IChannelStreaming,
    SendMarkdownOptions,
};
use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType, ResponseAttribution, ResponseFeedbackPort,
};
use sb_js::JsString;
use sb_rt::{Hooks, Thrown, detach, sleep, start};
use sb_security::security::auth::{AuthManager, AuthOptions};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;

const BOT: &str = "1000";

#[derive(Default)]
struct Fake {
    lines: RefCell<Vec<String>>,
    socket: RefCell<Option<UnboundedSender<Message>>>,
    gateway_url: RefCell<String>,
    sequence: Cell<u64>,
    message_id: Cell<u64>,
    last_sent: RefCell<Value>,
    failures: RefCell<HashMap<String, Vec<u16>>>,
}

type Heard = Rc<Fake>;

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
        self.lines.borrow_mut().push(masked(line.as_ref()));
    }

    fn send(&self, message: Message) {
        let socket = self.socket.borrow();
        socket.as_ref().unwrap().send(message).unwrap();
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
                "session_start_limit": { "total": 1000, "remaining": 999, "reset_after": 0,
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
    // `discord.js` writes the `@` of `@original` as `%40`.
    let path = request
        .uri()
        .path()
        .replace("/api/v10", "")
        .replace('@', "%40");
    let body = request.into_body().collect().await;
    let body = body.map(|b| b.to_bytes()).unwrap_or_default();
    let body = String::from_utf8_lossy(&body).into_owned();
    let space = if body.is_empty() { "" } else { " " };
    fake.log(format!("{method} {path}{space}{body}"));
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

async fn gateway(listener: TcpListener, fake: Heard) -> Result<(), Thrown> {
    loop {
        let (stream, _) = listener.accept().await.map_err(thrown)?;
        let socket = tokio_tungstenite::accept_async(stream)
            .await
            .map_err(thrown)?;
        let (mut sink, mut frames) = socket.split();
        let (sender, mut outgoing) = unbounded_channel::<Message>();
        *fake.socket.borrow_mut() = Some(sender);
        detach("gateway writer", async move {
            while let Some(message) = outgoing.recv().await {
                if sink.send(message).await.is_err() {
                    break;
                }
            }
            Ok(())
        });
        fake.send(Message::text(
            json!({ "op": 10, "d": { "heartbeat_interval": 45_000 } }).to_string(),
        ));
        let fake = fake.clone();
        detach("gateway reader", async move {
            while let Some(Ok(frame)) = frames.next().await {
                if let Message::Close(Some(close)) = &frame {
                    fake.log(format!("closed {}", u16::from(close.code)));
                    continue;
                }
                let Ok(text) = frame.to_text() else { continue };
                let Ok(payload) = serde_json::from_str::<Value>(text) else {
                    continue;
                };
                match payload["op"].as_u64() {
                    Some(1) => fake.send(Message::text(json!({ "op": 11, "d": null }).to_string())),
                    Some(2) => {
                        fake.log(format!("identify {}", payload["d"]["intents"]));
                        let url = fake.gateway_url.borrow().clone();
                        fake.dispatch(
                            "READY",
                            json!({
                                "v": 10, "user": bot_user(),
                                "guilds": [{ "id": "900", "unavailable": true }],
                                "session_id": "session", "resume_gateway_url": url,
                                "application": { "id": BOT, "flags": 0 },
                            }),
                        );
                        fake.dispatch("GUILD_CREATE", guild());
                    }
                    Some(6) => {
                        let session = payload["d"]["session_id"].as_str().unwrap_or_default();
                        fake.log(format!("resume {session}"));
                        fake.dispatch("RESUMED", json!({}));
                    }
                    _ => {}
                }
            }
            Ok(())
        });
    }
}

/// Until nothing has been written for a while.
async fn quiet(fake: &Fake) {
    let mut seen = usize::MAX;
    for _ in 0..100 {
        if seen == fake.lines.borrow().len() {
            break;
        }
        seen = fake.lines.borrow().len();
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

async fn step(fake: &Heard, bot: &DiscordChannel, interaction: &Cell<u64>, step: &Value) {
    let kind = step[0].as_str().unwrap();
    let a = |i: usize| step[i].as_str().unwrap().to_owned();
    let units = |i: usize| JsString::from(step[i].as_str().unwrap());
    let interact = |extra: Value| {
        interaction.set(interaction.get() + 1);
        let mut data = json!({
            "id": interaction.get().to_string(), "application_id": BOT, "token": "itok",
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
            fake.send(Message::Close(Some(CloseFrame {
                code: 4000.into(),
                reason: "".into(),
            })));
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

#[test]
fn the_frames_of_a_session_are_those_of_the_original() {
    let folder = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-channels/W3-CH2"
    );
    let read = |name: &str| -> Value {
        let text = std::fs::read_to_string(format!("{folder}/{name}")).unwrap();
        serde_json::from_str(&text).unwrap()
    };
    let script = read("wire.steps.json");
    let expected: Vec<String> = serde_json::from_value(read("wire.json")).unwrap();

    let fake: Heard = Rc::default();
    fake.message_id.set(7000);
    for (id, status) in [("997", 429), ("996", 500)] {
        fake.failures
            .borrow_mut()
            .insert(id.to_owned(), vec![status]);
    }
    common::init_logger();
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

        let interaction = Cell::new(3000);
        for one in script["steps"].as_array().unwrap() {
            let named = one[1].as_str().unwrap_or_default();
            fake.log(format!("> {} {named}", one[0].as_str().unwrap()).trim());
            step(&fake, &bot, &interaction, one).await;
            quiet(&fake).await;
        }
    });

    let lines = heard.lines.borrow();
    let shown = lines.join("\n");
    for (i, (got, want)) in lines.iter().zip(&expected).enumerate() {
        assert_eq!(got, want, "line {i}\n{shown}");
    }
    assert_eq!(lines.len(), expected.len(), "{shown}");
}
