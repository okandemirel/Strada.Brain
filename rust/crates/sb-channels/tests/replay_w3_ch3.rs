//! Replays the scenarios recorded from the TypeScript original by
//! `rust/fixtures/sb-channels/W3-CH3/record.ts`; the stand-ins are the script's. One test, since
//! the logger's ring buffer is the process's.
#![allow(clippy::unwrap_used, clippy::string_slice)]

mod common;
mod slack;

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use common::*;
use sb_channels::channels::slack::app::outbound::UploadOptions;
use sb_channels::channels::slack::app::{
    SlackChannel, compose_slack_chat_id, parse_slack_chat_id, resolve_slack_http_port,
};
use sb_channels::channels::slack::blocks::{
    create_confirmation_blocks, create_help_blocks, create_modal_view, create_processing_block,
    create_streaming_block, create_text_input, split_long_text,
};
use sb_channels::channels::slack::bolt::{
    Ack, ActionArgs, CommandArgs, EventArgs, MessageArgs, Respond, Say, SlackError,
};
use sb_channels::channels::slack::commands::open_generate_modal;
use sb_channels::channels::slack::formatters::{
    escape_slack_text, format_to_slack_mrkdwn, truncate_for_slack,
};
use sb_channels::channels::slack::rate_limiter::{
    CustomTiers, SlackRateLimiter, StreamingRateLimiter, TierOverride,
};
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver, IChannelSender,
    IChannelStreaming, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::learning::feedback::response_attribution::{
    ResponseAttribution, ResponseFeedbackPort,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay};
use sb_rt::{Hooks, Task, set_immediate, sleep, start, use_virtual_time};
use slack::{Clock, World};

/// Turns of the loop enough for everything that is ready, the stand-ins' answers included.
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

fn number(n: f64) -> String {
    js(&sb_replay::number(n))
}

fn watch<T: Clone + 'static, E: std::fmt::Display + Clone + 'static>(
    name: impl Into<String>,
    promise: Task<Result<T, E>>,
    shown: impl Fn(T) -> String + 'static,
) {
    let name = name.into();
    let _ = start(async move {
        match promise.await {
            Ok(value) => log(format!("{name} ok {}", shown(value))),
            Err(error) => log(format!("{name} err {error}")),
        }
    });
}

fn unit((): ()) -> String {
    "undefined".to_owned()
}

/// A text of a scenario: a string, or `[piece, times]`.
fn long(value: &Value) -> JsString {
    match value.as_array() {
        Some([piece, times]) => {
            let piece = piece.as_str().unwrap();
            let mut out = JsString::from("");
            for _ in 0..sb_replay::to_number(times) as usize {
                out.push(piece);
            }
            out
        }
        _ => value.as_str().unwrap().clone(),
    }
}

fn long_of(value: &Value, key: &str) -> Option<JsString> {
    value
        .get(key)
        .filter(|v| !matches!(v, Value::Null))
        .map(long)
}

// ─── pure functions ──────────────────────────────────────────────────────────

fn pure(op: &str, input: &Value) -> Option<Outcome> {
    let value = |key: &str| long_of(input, key);
    let string = |s: JsString| Outcome::Ok(Value::String(s));
    let strings = |key: &str| {
        input.get(key).and_then(Value::as_array).map(|a| {
            a.iter()
                .map(|s| s.as_str().unwrap().clone())
                .collect::<Vec<_>>()
        })
    };
    Some(match op {
        "mrkdwn" => string(format_to_slack_mrkdwn(&value("text").unwrap())),
        "truncate" => string(truncate_for_slack(&value("text").unwrap())),
        "escape" => string(escape_slack_text(&value("text").unwrap())),
        "help" => {
            let name = str_of(input, "name").unwrap_or_else(|| "Strada Brain".to_owned());
            Outcome::Ok(Value::Array(create_help_blocks(&name)))
        }
        "confirmation" => {
            let options =
                strings("options").unwrap_or_else(|| vec!["Approve".into(), "Deny".into()]);
            Outcome::Ok(Value::Array(create_confirmation_blocks(
                &value("question").unwrap(),
                value("details").as_ref(),
                &str_of(input, "prefix").unwrap(),
                &options,
            )))
        }
        "processing" => Outcome::Ok(Value::Array(create_processing_block(
            &value("text").unwrap(),
        ))),
        "streaming" => Outcome::Ok(Value::Array(create_streaming_block(
            &value("text").unwrap(),
        ))),
        "modal" => {
            let blocks = (0..num_of(input, "blocks").unwrap() as usize)
                .map(|n| {
                    obj([
                        ("type", text("divider")),
                        ("block_id", text(&format!("b{n}"))),
                    ])
                })
                .collect();
            Outcome::Ok(create_modal_view(
                &value("title").unwrap(),
                blocks,
                value("submit").as_ref(),
                &value("callback").unwrap(),
            ))
        }
        "textInput" => Outcome::Ok(create_text_input(
            &value("id").unwrap(),
            &value("label").unwrap(),
            value("placeholder").as_ref(),
            flag(input, "multiline"),
            value("initial").as_ref(),
            flag(input, "required"),
        )),
        "split" => {
            let max = num_of(input, "max").map_or(2900, |m| m as usize);
            let chunks = split_long_text(&value("text").unwrap(), max);
            Outcome::Ok(array(chunks.into_iter().map(Value::String)))
        }
        "compose" => Outcome::Ok(text(&compose_slack_chat_id(
            &str_of(input, "channel").unwrap(),
            str_of(input, "thread").as_deref(),
        ))),
        "parse" => {
            let parsed = parse_slack_chat_id(&str_of(input, "id").unwrap());
            let mut out = sb_js::json::Object::new();
            out.insert("channelId", parsed.channel_id.as_str());
            if let Some(thread) = parsed.thread_ts {
                out.insert("threadTs", thread.as_str());
            }
            Outcome::Ok(Value::Object(out))
        }
        "port" => match resolve_slack_http_port(str_of(input, "raw").as_deref()) {
            Ok(port) => Outcome::Ok(sb_replay::number(port)),
            Err(e) => Outcome::error("Error", e.to_string()),
        },
        _ => return None,
    })
}

// ─── rate limiters ───────────────────────────────────────────────────────────

fn tiers(value: &Value) -> CustomTiers {
    let tier = |key: &str| {
        value.get(key).map(|t| TierOverride {
            requests_per_minute: num_of(t, "requestsPerMinute"),
            requests_per_hour: num_of(t, "requestsPerHour"),
            burst_allowance: num_of(t, "burstAllowance"),
        })
    };
    CustomTiers {
        tier1: tier("tier1"),
        tier2: tier("tier2"),
        tier3: tier("tier3"),
        tier4: tier("tier4"),
    }
}

async fn limiter(input: Value, clock: Clock) {
    let one = SlackRateLimiter::new(tiers(input.get("tiers").unwrap()), Rc::new(|| 0.5));
    let mut n = 0;
    for step in list(&input, "steps") {
        if let Some(method) = str_of(step, "acquire") {
            n += 1;
            let name = format!("acquire {n}");
            let acquired = one.acquire(&method, num_of(step, "tier").unwrap() as u8);
            let _ = start(async move {
                match acquired.await {
                    Ok(()) => log(format!("{name} ok {}", number(clock.since()))),
                    Err(e) => log(format!("{name} err {} {e}", number(clock.since()))),
                }
            });
        } else {
            advance(num_of(step, "advance").unwrap()).await;
        }
        drain().await;
    }
}

async fn stream_limiter(input: Value, clock: Clock) {
    let rate = input.get("rate").filter(|r| !matches!(r, Value::Null));
    let one = Rc::new(StreamingRateLimiter::new(
        rate.map_or(2.0, sb_replay::to_number),
    ));
    let mut n = 0;
    for step in list(&input, "steps") {
        if step.get("should").is_some() {
            log(format!(
                "should {} {}",
                number(clock.since()),
                one.should_update()
            ));
        } else if step.get("acquire").is_some() {
            n += 1;
            let name = format!("acquire {n}");
            let acquired = one.acquire();
            let _ = start(async move {
                acquired.await;
                log(format!("{name} ok {}", number(clock.since())));
            });
        } else {
            advance(num_of(step, "advance").unwrap()).await;
        }
        drain().await;
    }
}

// ─── the channel ─────────────────────────────────────────────────────────────

struct Feedback;

impl ResponseFeedbackPort for Feedback {
    fn record_response(&self, chat_id: &str, message_ref: &str, attribution: ResponseAttribution) {
        log(format!(
            "record {chat_id} {message_ref} {}",
            attribution.run_id.unwrap_or_default()
        ));
    }

    fn react(
        &self,
        r#type: sb_contracts::learning::feedback::response_attribution::ReactionType,
        target: sb_contracts::learning::feedback::response_attribution::ReactionTarget,
        user_id: Option<&str>,
        source: sb_contracts::learning::feedback::response_attribution::ReactionSource,
    ) -> bool {
        let mut shown = sb_js::json::Object::new();
        shown.insert("chatId", target.chat_id.as_str());
        if let Some(reference) = &target.message_ref {
            shown.insert("messageRef", reference.as_str());
        }
        log(format!(
            "react {} {} {} {}",
            r#type.as_str(),
            js(&Value::Object(shown)),
            user_id.unwrap_or("undefined"),
            source.as_str()
        ));
        true
    }
}

/// The time of a message, moved onto the recording's clock where it was read from ours.
fn time(timestamp: f64, clock: Clock) -> String {
    if timestamp.is_nan() {
        return "\"NaN\"".to_owned();
    }
    let since = timestamp - clock.0;
    if (0.0..1e9).contains(&since) {
        number(1_700_000_000_000.0 + since.round())
    } else {
        number(timestamp)
    }
}

fn handler(channel: SlackChannel, gates: Gates, clock: Clock) -> MessageHandler {
    let answers = Rc::new(Cell::new(0));
    Rc::new(move |msg: IncomingMessage| {
        let files = msg.attachments.as_ref().map_or(Value::Null, |files| {
            array(files.iter().map(|f| {
                array([
                    text(f.r#type.as_str()),
                    text(&f.name),
                    f.url.as_deref().map_or(Value::Null, text),
                    f.mime_type.as_deref().map_or(Value::Null, text),
                    f.size.map_or(Value::Null, sb_replay::number),
                    f.data.as_deref().map_or(Value::Null, |d| text(&base64(d))),
                ])
            }))
        });
        let length = msg.text.len();
        let shown = if length > 80 {
            let mut shown = JsString::from(format!("{length}:").as_str());
            shown.push(&msg.text.substring(length as i64 - 80, None));
            shown
        } else {
            msg.text.clone()
        };
        let optional = |v: &Option<String>| v.as_deref().map_or(Value::Null, text);
        let line = array([
            text(msg.channel_type.as_str()),
            text(&msg.chat_id),
            optional(&msg.conversation_id),
            text(&msg.user_id),
            Value::String(shown),
            optional(&msg.reply_to),
        ]);
        let mut line = js(&line);
        line.pop();
        log(format!(
            "handler {line},{},{}]",
            time(msg.timestamp, clock),
            js(&files)
        ));
        let value = msg.text.to_string_lossy();
        let held = value.starts_with("slow").then(|| gates.wait(&value));
        let channel = channel.clone();
        let answers = answers.clone();
        Box::pin(async move {
            if let Some(held) = held {
                held.await.map_err(error)?;
            }
            if let Some(rest) = value.strip_prefix("boom") {
                let message = rest.get(1..).filter(|r| !r.is_empty());
                return Err(error(message.unwrap_or("handler failed")));
            }
            if value.starts_with("ask") {
                let chosen = start(async move {
                    channel
                        .request_confirmation(ConfirmationRequest {
                            chat_id: msg.chat_id.clone(),
                            user_id: Some(msg.user_id.clone()),
                            question: msg.text.clone(),
                            options: vec!["Yes".into(), "No".into()],
                            details: None,
                        })
                        .await
                })
                .await?;
                answers.set(answers.get() + 1);
                log(format!("answer {} {chosen}", answers.get()));
            }
            Ok(())
        })
    })
}

async fn channel(input: Value, clock: Clock) {
    let gates = Gates::default();
    let world = World::new(input.get("plans"), gates.clone(), clock);
    let (deps, listeners) = slack::deps(&input, world.clone(), gates.clone());
    let slack = SlackChannel::new(slack::config(&input), deps).unwrap();
    if !flag(&input, "noFeedback") {
        slack.set_feedback_handler(Some(Rc::new(Feedback)));
    }
    if !flag(&input, "noHandler") {
        slack.on_message(handler(slack.clone(), gates.clone(), clock));
    }

    let answer = |name: &'static str| -> Ack {
        let world = world.clone();
        Rc::new(move |value: Value| {
            let value = match value {
                Value::Undefined => "undefined".to_owned(),
                value => js(&value),
            };
            world.done(name, &value)
        })
    };
    let say: Say = {
        let world = world.clone();
        Rc::new(move |value: Value| world.call("say", &js(&value)))
    };
    let ack = answer("ack");
    let respond: Respond = answer("respond");

    for step in list(&input, "steps") {
        let parts = list(step, "do");
        let op = parts[0].as_str().unwrap().to_string_lossy();
        let a = |i: usize| parts.get(i + 1).cloned().unwrap_or(Value::Undefined);
        let s = |i: usize| a(i).as_str().unwrap().to_string_lossy();
        let opt = |i: usize| a(i).as_str().map(JsString::to_string_lossy);
        let channel = slack.clone();
        match op.as_str() {
            "connect" => watch(op, start(async move { channel.connect().await }), unit),
            "disconnect" => watch(op, start(async move { channel.disconnect().await }), unit),
            "healthy" => log(format!("healthy {}", channel.healthy())),
            "claims" => log(format!("claims {} {}", s(0), channel.claims(&s(0)))),
            "release" => gates.release(&s(0), opt(1)),
            "advance" => advance(sb_replay::to_number(&a(0))).await,
            "message" => {
                let listener = listeners.borrow().message.clone().unwrap();
                let args = MessageArgs {
                    message: a(0),
                    say: say.clone(),
                };
                watch(op, start(listener(args)), unit);
            }
            "action" => {
                let listener = listeners.borrow().action.clone().unwrap();
                let body = a(0);
                let action = list(&body, "actions").first().cloned().unwrap();
                let args = ActionArgs {
                    ack: ack.clone(),
                    body,
                    action,
                };
                watch(op, start(listener(args)), unit);
            }
            "event" => {
                let listener = listeners.borrow().events.get(&s(0)).cloned().unwrap();
                let body = match a(2) {
                    Value::Undefined => Value::Object(Default::default()),
                    body => body,
                };
                let args = EventArgs { event: a(1), body };
                watch(format!("event {}", s(0)), start(listener(args)), unit);
            }
            "command" => {
                let listener = listeners.borrow().commands.get(&s(0)).cloned().unwrap();
                let args = CommandArgs {
                    ack: ack.clone(),
                    respond: respond.clone(),
                    client: Rc::new(world.clone()),
                    body: a(1),
                };
                watch(op, start(listener(args)), unit);
            }
            "error" => {
                let listener = listeners.borrow().error.clone().unwrap();
                watch(op, start(listener(SlackError::new(s(0)))), unit);
            }
            "sendText" => {
                let (chat, body) = (s(0), long(&a(1)));
                watch(
                    op,
                    start(async move { channel.send_text(&chat, &body).await }),
                    unit,
                );
            }
            "sendMarkdown" => {
                let (chat, body) = (s(0), long(&a(1)));
                let options = opt(2).map(|run| SendMarkdownOptions {
                    response_attribution: Some(ResponseAttribution {
                        instinct_ids: Vec::new(),
                        warned_rules: Vec::new(),
                        run_id: Some(run),
                        requester_user_id: None,
                    }),
                });
                let sent = start(async move { channel.send_markdown(&chat, &body, options).await });
                watch(op, sent, unit);
            }
            "typing" => {
                let chat = s(0);
                let sent = start(async move { channel.send_typing_indicator(&chat).await });
                watch(op, sent, unit);
            }
            "confirm" => {
                let request = ConfirmationRequest {
                    chat_id: s(0),
                    question: long(&a(1)),
                    options: a(2)
                        .as_array()
                        .map(|o| o.iter().map(|s| s.as_str().unwrap().clone()).collect())
                        .unwrap_or_default(),
                    user_id: opt(3),
                    details: Some(a(4))
                        .filter(|d| !matches!(d, Value::Null | Value::Undefined))
                        .map(|d| long(&d)),
                };
                let name = format!("confirm {}", s(0));
                let asked = start(async move { channel.request_confirmation(request).await });
                watch(name, asked, |v| quoted_js(&v));
            }
            "modal" => {
                let (trigger, view) = (s(0), a(1));
                let opened = start(async move { channel.open_modal(&trigger, view).await });
                watch(op, opened, unit);
            }
            "generateModal" => {
                let opened = open_generate_modal(&world, &s(0), &s(1));
                let opened = start(async move { opened.await.map(drop) });
                watch(op, opened, unit);
            }
            "upload" => {
                let (chat, data, name) = (s(0), unbase64(&s(1)), long(&a(2)));
                let options = a(3);
                let options = UploadOptions {
                    thread_ts: str_of(&options, "threadTs"),
                    initial_comment: long_of(&options, "initialComment"),
                    title: long_of(&options, "title"),
                };
                let sent = start(async move {
                    channel
                        .upload_file(&chat, data.into(), &name, Some(options))
                        .await
                });
                watch(op, sent, unit);
            }
            "start" => {
                let chat = s(0);
                let started = start(async move { channel.start_streaming_message(&chat).await });
                watch(op, started, |id| quoted(&id.unwrap()));
            }
            "update" | "finalize" => {
                let (chat, id, body) = (s(0), s(1), long(&a(2)));
                let finalize = op == "finalize";
                let sent = start(async move {
                    if finalize {
                        channel.finalize_streaming_message(&chat, &id, &body).await
                    } else {
                        channel.update_streaming_message(&chat, &id, &body).await
                    }
                });
                watch(op, sent, unit);
            }
            other => panic!("unknown step {other}"),
        }
        if step.get("now").is_none() {
            drain().await;
        }
    }
    drain().await;
}

// ─── run ─────────────────────────────────────────────────────────────────────

/// Runs one scenario on a runtime of its own and returns its log.
fn scenario(case: &Case) -> Outcome {
    reset_events();
    let (op, input) = (case.op.clone(), case.input.clone());
    let hooks = Hooks {
        rejection: Box::new(|_, thrown| log(format!("unhandled {}", thrown.0))),
        ..Hooks::default()
    };
    sb_rt::run_with(hooks, async move {
        use_virtual_time();
        let clock = Clock::now();
        match op.as_str() {
            "channel" => channel(input, clock).await,
            "limiter" => limiter(input, clock).await,
            "streamLimiter" => stream_limiter(input, clock).await,
            other => panic!("unknown operation {other}"),
        }
        drain().await;
    })
    .unwrap();
    Outcome::Ok(array(events().iter().map(|line| text(line))))
}

fn run(case: &Case) -> Outcome {
    pure(&case.op, &case.input).unwrap_or_else(|| scenario(case))
}

#[test]
fn replays_the_recorded_slack_channel() {
    init_logger();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-channels/W3-CH3");
    assert_replay(&folder.join("scenarios.json"), run);
    // Inputs drawn after the port was written (`SB_SEED=550217`).
    assert_replay(&folder.join("heldout.json"), run);
}
