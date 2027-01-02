//! Replays the scenarios recorded from the TypeScript original by
//! `rust/fixtures/sb-channels/W3-CH2/record.ts`; the stand-ins are the script's. One test, since
//! the logger's ring buffer is the process's.
#![allow(clippy::unwrap_used, clippy::string_slice)]

mod common;
mod discord_common;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;

use common::*;
use discord_common::*;
use sb_channels::channels::discord::bot::client::*;
use sb_channels::channels::discord::bot::{DiscordChannel, DiscordOptions};
use sb_channels::channels::discord::commands::{get_default_slash_commands, reload_command};
use sb_channels::channels::discord::formatters::{
    format_to_discord_markdown, truncate_for_discord,
};
use sb_channels::channels::discord::rate_limiter::{DiscordRateLimiter, RateLimitConfig};
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelSender, IChannelStreaming,
    MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::learning::feedback::response_attribution::ResponseAttribution;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, assert_replay};
use sb_rt::{Hooks, date_now, set_immediate, sleep, start, use_virtual_time};

async fn drain() {
    for _ in 0..10 {
        set_immediate().await;
    }
}

async fn advance(ms: f64) {
    drain().await;
    sleep(ms).await;
    drain().await;
}

/// The recording's clock: what a scenario's time is counted from.
#[derive(Clone, Copy)]
struct Clock(f64);

impl Clock {
    fn since(self) -> f64 {
        (date_now() - self.0).round()
    }
}

fn watch<T: Clone + 'static>(
    name: String,
    promise: impl std::future::Future<Output = Result<T, AppError>> + 'static,
    shown: impl FnOnce(T) -> String + 'static,
) {
    let promise = start(promise);
    let _ = start(async move {
        match promise.await {
            Ok(value) => log(format!("{name} ok {}", shown(value))),
            Err(error) => log(format!("{name} err {}", error.message)),
        }
    });
}

fn unit((): ()) -> String {
    "undefined".to_owned()
}

fn attribution(run: &str) -> ResponseAttribution {
    ResponseAttribution {
        instinct_ids: Vec::new(),
        warned_rules: Vec::new(),
        run_id: Some(run.to_owned()),
        requester_user_id: None,
    }
}

fn incoming(msg: &IncomingMessage, clock: Clock) -> String {
    let mut out = Object::new();
    out.insert("channelType", text(msg.channel_type.as_str()));
    out.insert("chatId", text(&msg.chat_id));
    if let Some(token) = &msg.reply_token {
        out.insert("replyToken", text(token));
    }
    out.insert("userId", text(&msg.user_id));
    out.insert("text", Value::String(msg.text.clone()));
    if let Some(attachments) = &msg.attachments {
        let list = attachments.iter().map(|a| {
            let mut one = Object::new();
            one.insert("type", text(a.r#type.as_str()));
            one.insert("name", text(&a.name));
            one.insert("url", text(a.url.as_deref().unwrap_or_default()));
            if let Some(mime) = &a.mime_type {
                one.insert("mimeType", text(mime));
            }
            one.insert("size", sb_replay::number(a.size.unwrap()));
            if let Some(data) = &a.data {
                one.insert("data", text(&base64(data)));
            }
            Value::Object(one)
        });
        out.insert("attachments", array(list));
    }
    if let Some(reply_to) = &msg.reply_to {
        out.insert("replyTo", text(reply_to));
    }
    // A slash command is stamped with the clock; a message carries its own time.
    let at = if msg.reply_token.is_some() {
        msg.timestamp - clock.0
    } else {
        msg.timestamp
    };
    out.insert("timestamp", sb_replay::number(at.round()));
    js(&Value::Object(out))
}

fn command_options(step: &Value) -> Vec<CommandOption> {
    list(step, "options")
        .iter()
        .map(|o| CommandOption {
            name: str_of(o, "name").unwrap(),
            kind: num_of(o, "type").unwrap(),
            value: o.get("value").cloned().unwrap_or(Value::Undefined),
        })
        .collect()
}

fn deliver(world: &Rc<World>, step: &[Value]) {
    let kind = step[0].as_str().unwrap().to_string_lossy();
    let a = step.get(1).cloned().unwrap_or(Value::Null);
    let number = |i: usize| step.get(i).map(sb_replay::to_number).unwrap();
    let event = match kind.as_str() {
        "message" => ClientEvent::Message(Rc::new(DiscordMessage {
            author_bot: flag(&a, "bot"),
            author_id: str_of(&a, "author").unwrap(),
            member_roles: strings(a.get("roles")),
            content: a.get("content").and_then(Value::as_str).unwrap().clone(),
            channel_id: str_of(&a, "channel").unwrap(),
            attachments: list(&a, "attachments")
                .iter()
                .map(|x| MessageAttachment {
                    name: str_of(x, "name"),
                    content_type: str_of(x, "contentType"),
                    url: str_of(x, "url").unwrap(),
                    size: num_of(x, "size").unwrap(),
                })
                .collect(),
            reference_message_id: str_of(&a, "reference"),
            created_at: num_of(&a, "at").unwrap_or(0.0),
            actions: Rc::new(FakeMessage {
                world: world.clone(),
                id: str_of(&a, "id").unwrap(),
                channel: str_of(&a, "channel").unwrap(),
                text_based: a.get("textBased").and_then(Value::as_bool).unwrap_or(true),
                typing: !flag(&a, "noTyping"),
            }),
        })),
        "interaction" => {
            let id = str_of(&a, "id").unwrap();
            ClientEvent::Interaction(Rc::new(DiscordInteraction {
                id: id.clone(),
                channel_id: str_of(&a, "channel").unwrap(),
                user_id: str_of(&a, "user").unwrap(),
                member_roles: strings(a.get("roles")),
                kind: match str_of(&a, "type").unwrap().as_str() {
                    "button" => InteractionKind::Button {
                        custom_id: str_of(&a, "customId").unwrap(),
                    },
                    "chat" => InteractionKind::ChatInput {
                        command_name: str_of(&a, "command").unwrap(),
                        options: command_options(&a),
                    },
                    _ => InteractionKind::Other,
                },
                actions: Rc::new(FakeInteraction {
                    world: world.clone(),
                    id,
                }),
            }))
        }
        "reaction" => {
            let table = |key: &str| {
                object_of(a.get(key))
                    .iter()
                    .map(|(id, roles)| (id.to_string_lossy(), strings(Some(roles)).unwrap()))
                    .collect()
            };
            let guild = flag(&a, "guild").then(|| {
                Rc::new(FakeGuild {
                    world: world.clone(),
                    cached: table("cached"),
                    members: table("members"),
                }) as Rc<dyn Guild>
            });
            ClientEvent::ReactionAdd {
                reaction: Rc::new(FakeReaction {
                    world: world.clone(),
                    partial: flag(&a, "partial"),
                    emoji: str_of(&a, "emoji"),
                    message: str_of(&a, "message").unwrap(),
                    channel: str_of(&a, "channel").unwrap(),
                    guild,
                }),
                user_id: str_of(&a, "user").unwrap(),
                user_bot: flag(&a, "bot"),
            }
        }
        "ready" => ClientEvent::Ready,
        "error" => ClientEvent::Error {
            message: a.as_str().unwrap().to_string_lossy(),
        },
        "warn" => ClientEvent::Warn {
            info: a.as_str().unwrap().to_string_lossy(),
        },
        "shardDisconnect" => ClientEvent::ShardDisconnect {
            code: (a != Value::Null).then(|| number(1)),
            shard_id: number(2),
        },
        "shardReconnecting" => ClientEvent::ShardReconnecting {
            shard_id: number(1),
        },
        "shardResume" => ClientEvent::ShardResume {
            shard_id: number(1),
            replayed_events: number(2),
        },
        "invalidated" => ClientEvent::Invalidated,
        other => panic!("unknown step {other}"),
    };
    world.emit(event);
}

fn handler(
    channel: &DiscordChannel,
    world: &Rc<World>,
    plan: Vec<String>,
    clock: Clock,
) -> MessageHandler {
    let plan = Rc::new(RefCell::new(VecDeque::from(plan)));
    let (channel, gates) = (channel.clone(), world.gates.clone());
    Rc::new(move |msg: IncomingMessage| {
        log(format!("handler {}", incoming(&msg, clock)));
        let next = plan.borrow_mut().pop_front();
        let next = next.unwrap_or_else(|| "ok".to_owned());
        let (what, rest) = next.split_once(':').unwrap_or((&next, &next));
        let (what, rest) = (what.to_owned(), rest.to_owned());
        let channel = channel.clone();
        let held = (what == "hang").then(|| gates.wait("handler"));
        Box::pin(async move {
            let said = JsString::from(rest.as_str());
            match what.as_str() {
                "throw" => Err(AppError::new(rest)),
                "send" => {
                    let (channel, chat) = (channel.clone(), msg.chat_id.clone());
                    start(async move { channel.send_text(&chat, &said).await }).await
                }
                "markdown" => {
                    let options = SendMarkdownOptions {
                        response_attribution: Some(attribution("run-h")),
                    };
                    let chat = msg.chat_id.clone();
                    start(async move { channel.send_markdown(&chat, &said, Some(options)).await })
                        .await
                }
                _ => match held {
                    Some(held) => held.await.map_err(AppError::new),
                    None => Ok(()),
                },
            }
        })
    })
}

async fn scenario(input: Value) -> Vec<String> {
    reset_events();
    let clock = Clock(date_now());
    let world = World::new(&input);
    let commands = if flag(&input, "commands") {
        get_default_slash_commands()
    } else {
        Vec::new()
    };
    let bot = DiscordChannel::new(
        "tok",
        auth(input.get("auth")),
        DiscordOptions {
            guild_id: str_of(&input, "guildId"),
            slash_commands: commands,
        },
        world.deps(None),
    );
    if !flag(&input, "noHandler") {
        let plan = strings(input.get("handler")).unwrap_or_default();
        bot.on_message(handler(&bot, &world, plan, clock));
    }
    if input.get("feedback").and_then(Value::as_bool) != Some(false) {
        bot.set_feedback_handler(Some(Rc::new(Feedback {
            react: true,
            mask_time: false,
        })));
    }
    let streams: Rc<RefCell<Vec<String>>> = Rc::default();
    for (index, step) in list(&input, "steps").iter().enumerate() {
        let n = index + 1;
        let done = list(step, "do");
        let kind = done[0].as_str().unwrap().to_string_lossy();
        let string = |i: usize| {
            done.get(i)
                .and_then(Value::as_str)
                .map(JsString::to_string_lossy)
        };
        let units = |i: usize| {
            done.get(i)
                .and_then(Value::as_str)
                .cloned()
                .unwrap_or_default()
        };
        let a = string(1).unwrap_or_default();
        let stream_of = |i: usize| {
            let at = sb_replay::to_number(&done[i]) as usize;
            streams
                .borrow()
                .get(at)
                .cloned()
                .unwrap_or_else(|| "none".to_owned())
        };
        let channel = bot.clone();
        match kind.as_str() {
            "connect" => watch(
                format!("connect{n}"),
                async move { channel.connect().await },
                unit,
            ),
            "disconnect" => watch(
                format!("disconnect{n}"),
                async move { channel.disconnect().await },
                unit,
            ),
            "sendText" => {
                let said = units(2);
                watch(
                    format!("sendText{n}"),
                    async move { channel.send_text(&a, &said).await },
                    unit,
                );
            }
            "sendMarkdown" => {
                let said = units(2);
                let options = string(3).map(|run| SendMarkdownOptions {
                    response_attribution: Some(attribution(&run)),
                });
                watch(
                    format!("sendMarkdown{n}"),
                    async move { channel.send_markdown(&a, &said, options).await },
                    unit,
                );
            }
            "typing" => watch(
                format!("typing{n}"),
                async move { channel.send_typing_indicator(&a).await },
                unit,
            ),
            "confirm" => {
                let request = ConfirmationRequest {
                    chat_id: a,
                    question: units(2),
                    options: done[3]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|v| v.as_str().unwrap().clone())
                        .collect(),
                    details: done
                        .get(4)
                        .and_then(Value::as_str)
                        .cloned()
                        .map(Value::String),
                    user_id: string(5),
                };
                watch(
                    format!("confirm{n}"),
                    async move { channel.request_confirmation(request).await },
                    |value| quoted_js(&value),
                );
            }
            "startStream" => {
                let streams = streams.clone();
                watch(
                    format!("start{n}"),
                    async move {
                        let id = channel.start_streaming_message(&a).await?;
                        // The recording pushes in a `then` before the watcher's.
                        sb_rt::yield_now().await;
                        if let Some(id) = &id {
                            streams.borrow_mut().push(id.clone());
                        }
                        Ok(id)
                    },
                    |id: Option<String>| {
                        id.map_or_else(|| "undefined".to_owned(), |id| quoted(&id))
                    },
                );
            }
            "update" => {
                let (stream, said) = (stream_of(1), units(2));
                watch(
                    format!("update{n}"),
                    async move { channel.update_streaming_message("c", &stream, &said).await },
                    unit,
                );
            }
            "finalize" => {
                let (stream, said) = (stream_of(1), units(2));
                watch(
                    format!("finalize{n}"),
                    async move {
                        channel
                            .finalize_streaming_message("c", &stream, &said)
                            .await
                    },
                    unit,
                );
            }
            "createThread" => {
                let name = units(2);
                let duration = done
                    .get(3)
                    .filter(|v| **v != Value::Null)
                    .map(sb_replay::to_number);
                watch(
                    format!("createThread{n}"),
                    async move { channel.create_thread(&a, &name, duration).await },
                    |id| quoted(&id),
                );
            }
            "sendInThread" => {
                let said = units(2);
                let markdown = done.get(3).and_then(Value::as_bool).unwrap_or(false);
                watch(
                    format!("sendInThread{n}"),
                    async move { channel.send_in_thread(&a, &said, markdown).await },
                    unit,
                );
            }
            "advance" => advance(sb_replay::to_number(&done[1])).await,
            "release" => world.gates.release(&a, string(2)),
            "health" => log(format!("health {}", bot.is_healthy())),
            "claims" => log(format!("claims {a} {}", DiscordChannel::claims_chat_id(&a))),
            _ => deliver(&world, done),
        }
        if !flag(step, "now") {
            drain().await;
        }
    }
    // Nothing of one scenario runs into the next. A plan may hold the disconnect for good.
    let _ = start({
        let bot = bot.clone();
        async move { bot.disconnect().await }
    });
    drain().await;
    events().into_iter().map(bare_errors).collect()
}

/// The recording's logger writes `meta` as JSON, where an `Error` has nothing to show.
fn bare_errors(line: String) -> String {
    let Some(at) = line.strip_prefix("log ").and(line.find(" {")) else {
        return line;
    };
    let Ok(Value::Object(ref parsed)) = sb_js::json::parse(&line[at + 1..]) else {
        return line;
    };
    let mut meta = parsed.clone();
    let thrown = |v: &Value| v.get("name").is_some() && v.get("message").is_some();
    if !meta.get("error").is_some_and(thrown) {
        return line;
    }
    meta.insert("error", Value::Object(Object::new()));
    let meta = sb_js::json::stringify(&Value::Object(meta)).unwrap_or_default();
    format!("{} {meta}", &line[..at])
}

async fn limiter(input: Value) -> Vec<String> {
    reset_events();
    let clock = Clock(date_now());
    let config = input.get("config").unwrap();
    let default = RateLimitConfig::default();
    let limit = DiscordRateLimiter::new(RateLimitConfig {
        requests_per_second: num_of(config, "requestsPerSecond")
            .unwrap_or(default.requests_per_second),
        min_delay_ms: num_of(config, "minDelayMs").unwrap_or(default.min_delay_ms),
        burst_size: num_of(config, "burstSize").unwrap_or(default.burst_size),
        cooldown_ms: num_of(config, "cooldownMs").unwrap_or(default.cooldown_ms),
    });
    let mut n = 0;
    for step in list(&input, "steps") {
        let done = list(step, "do");
        let a = done
            .get(1)
            .filter(|v| **v != Value::Null)
            .map(sb_replay::to_number);
        match done[0].as_str().unwrap().to_string_lossy().as_str() {
            "acquire" => {
                n += 1;
                let (id, permit) = (n, start(limit.acquire()));
                let _ = start(async move {
                    permit.await;
                    log(format!("acquired {id} {}", clock.since()));
                });
            }
            "limit" => limit.report_rate_limit_error(a).unwrap(),
            "dispose" => limit.dispose(),
            _ => advance(a.unwrap()).await,
        }
        if !flag(step, "now") {
            drain().await;
        }
    }
    advance(5000.0).await;
    events()
}

fn spine(run: impl std::future::Future<Output = Vec<String>> + 'static) -> Vec<String> {
    let hooks = Hooks {
        rejection: Box::new(|_, thrown| log(format!("unhandled {}", thrown.0))),
        uncaught: Box::new(|thrown| log(format!("uncaught {}", thrown.0))),
    };
    sb_rt::run_with(hooks, async move {
        use_virtual_time();
        run.await
    })
    .unwrap()
}

fn run(case: &Case) -> Outcome {
    let input = case.input.clone();
    let lines = |lines: Vec<String>| Outcome::Ok(array(lines.iter().map(|l| text(l))));
    match case.op.as_str() {
        "scenario" => lines(spine(scenario(input))),
        "limiter" => lines(spine(limiter(input))),
        "format" => Outcome::Ok(Value::String(format_to_discord_markdown(
            input.get("text").and_then(Value::as_str).unwrap(),
        ))),
        "truncate" => Outcome::Ok(Value::String(truncate_for_discord(
            input.get("text").and_then(Value::as_str).unwrap(),
            num_of(&input, "max").unwrap(),
            flag(&input, "ellipsis"),
        ))),
        "commands" => Outcome::Ok(array(
            get_default_slash_commands()
                .iter()
                .map(|c| text(&js(&c.data))),
        )),
        "reload" => Outcome::Ok(text(&js(&reload_command().data))),
        other => panic!("unknown op {other}"),
    }
}

#[test]
fn replays_the_recorded_discord_channel() {
    init_logger();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-channels/W3-CH2");
    assert_replay(&folder.join("scenarios.json"), run);
    assert_replay(&folder.join("heldout.json"), run);
}
