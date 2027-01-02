//! Replays what `rust/fixtures/sb-channels/W3-CH3/bolt.ts` recorded under the channel: the Web
//! API client on planned answers, and Bolt's routing of payloads of every shape. One test, since
//! the logger's ring buffer is the process's.
#![allow(clippy::unwrap_used, clippy::string_slice)]

mod common;
mod slack;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;

use common::*;
use sb_channels::channels::slack::app::SlackChannel;
use sb_channels::channels::slack::bolt::app::{App, Environment};
use sb_channels::channels::slack::bolt::web::{
    Answer, SOCKET_MODE_RETRIES, TEN_RETRIES_IN_ABOUT_THIRTY_MINUTES, Transport, WebClient,
    WebClientOptions,
};
use sb_channels::channels::slack::bolt::{
    ActionArgs, BoltApp, Call, CommandArgs, EventArgs, ListenOptions, Listener, MessageArgs,
    SlackError, Upload, WebApi,
};
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver, IChannelStreaming,
};
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType, ResponseAttribution, ResponseFeedbackPort,
};
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, assert_replay};
use sb_rt::{Hooks, Task, set_immediate, sleep, start, use_virtual_time};
use slack::{Clock, World};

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

/// The arguments of a call as the script had them.
fn plain(value: &Value) -> Value {
    match value {
        Value::Object(members) => match str_of(value, "$js").as_deref() {
            Some("undefined") => Value::Undefined,
            Some(_) => Value::Number(sb_replay::to_number(value)),
            None => {
                let members = members.iter().map(|(k, v)| (k.clone(), plain(v)));
                Value::Object(members.collect::<Object>())
            }
        },
        Value::Array(items) => array(items.iter().map(plain)),
        value => value.clone(),
    }
}

/// The recorder's `random(seed)`.
fn random(state: &Cell<u32>) -> f64 {
    state.set(state.get().wrapping_add(0x6d2b_79f5));
    let mut t = state.get();
    t = (t ^ (t >> 15)).wrapping_mul(t | 1);
    t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
    f64::from(t ^ (t >> 14)) / 4_294_967_296.0
}

/// The network: shows each request and gives the next planned answer.
#[derive(Clone)]
struct Planned {
    answers: Rc<RefCell<VecDeque<Value>>>,
    clock: Clock,
}

impl Planned {
    fn new(clock: Clock) -> Self {
        Self {
            answers: Rc::default(),
            clock,
        }
    }

    fn plan(&self, input: &Value) {
        *self.answers.borrow_mut() = list(input, "answers").iter().cloned().collect();
    }
}

impl Transport for Planned {
    fn post(
        &self,
        url: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Task<Result<Answer, String>> {
        let header = |name: &str| {
            let found = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name));
            found.map_or("-", |(_, v)| v.as_str())
        };
        let kind = header("content-type");
        let mut body = if kind.starts_with("multipart/") {
            body.iter().map(|b| char::from(*b)).collect()
        } else {
            String::from_utf8(body).unwrap()
        };
        let mut kind = kind.to_owned();
        if let Some((_, boundary)) = kind.clone().split_once("boundary=") {
            kind = kind.replace(boundary, "BOUNDARY");
            body = body.replace(boundary, "BOUNDARY");
        }
        let line = format!(
            "post {} {url} {} {kind} {body}",
            number(self.clock.since()),
            header("authorization")
        );
        log(line.replace(&format!("{}{}", "xo", "xb-invented"), "<bot token>"));
        let planned = self.answers.borrow_mut().pop_front();
        let planned = planned.unwrap_or(Value::Object(Object::new()));
        start(async move {
            if let Some(ms) = num_of(&planned, "after") {
                sleep(ms).await;
            }
            if let Some(message) = str_of(&planned, "fail") {
                return Err(message);
            }
            Ok(Answer {
                status: num_of(&planned, "status").unwrap_or(200.0) as u16,
                retry_after: planned
                    .get("headers")
                    .and_then(|h| str_of(h, "retry-after")),
                body: str_of(&planned, "body")
                    .unwrap_or_else(|| r#"{"ok":true,"ts":"1.1"}"#.to_owned())
                    .into_bytes(),
            })
        })
    }
}

fn failure(error: &SlackError) -> String {
    js(&array([
        text(&error.message),
        error.code.as_deref().map_or(Value::Null, text),
        error.status_code.map_or(Value::Null, sb_replay::number),
    ]))
}

// ─── the Web API client ──────────────────────────────────────────────────────

async fn web(input: Value, clock: Clock) {
    let planned = Planned::new(clock);
    planned.plan(&input);
    let seed = num_of(&input, "seed").unwrap_or(1.0) as u32;
    let state = Cell::new(seed);
    let client = WebClient::new(
        &format!("{}{}", "xo", "xb-invented"),
        None,
        WebClientOptions {
            base_url: "https://slack.com/api/".to_owned(),
            retry: if flag(&input, "socket") {
                SOCKET_MODE_RETRIES
            } else {
                TEN_RETRIES_IN_ABOUT_THIRTY_MINUTES
            },
            transport: Rc::new(planned),
            random: Rc::new(move || random(&state)),
        },
    );
    let mut calls = 0;
    for step in list(&input, "steps") {
        if let Some(ms) = num_of(step, "advance") {
            advance(ms).await;
            continue;
        }
        calls += 1;
        let name = format!("call {calls}");
        if let Some(upload) = step.get("upload") {
            let optional = |key: &str| upload.get(key).and_then(Value::as_str).cloned();
            let done = client.upload(Upload {
                channel_id: str_of(upload, "channel_id").unwrap(),
                file: str_of(upload, "file").unwrap().into_bytes().into(),
                filename: optional("filename").unwrap(),
                initial_comment: optional("initial_comment"),
                title: optional("title"),
                thread_ts: str_of(upload, "thread_ts"),
            });
            done.react(move |done| {
                let at = number(clock.since());
                log(match done {
                    Ok(()) => format!("{name} ok {at}"),
                    Err(error) => format!("{name} err {at} {}", failure(error)),
                });
            });
        } else {
            let args = step.get("args").map_or(Value::Undefined, plain);
            let done = client.call(&str_of(step, "method").unwrap(), args);
            done.react(move |done| {
                let at = number(clock.since());
                log(match done {
                    Ok(answer) => {
                        let mut shown = answer.clone();
                        if let Value::Object(members) = &mut shown {
                            members.remove("response_metadata");
                        }
                        format!("{name} ok {at} {}", js(&shown))
                    }
                    Err(error) => format!("{name} err {at} {}", failure(error)),
                });
            });
        }
        if step.get("now").is_none() {
            drain().await;
        }
    }
    drain().await;
}

// ─── Bolt's routing ──────────────────────────────────────────────────────────

/// Bolt's `App` with a receiver that opens nothing.
struct Unopened(App);

impl BoltApp for Unopened {
    fn client(&self) -> Rc<dyn WebApi> {
        self.0.client()
    }
    fn message(&self, listener: Listener<MessageArgs>) {
        self.0.message(listener);
    }
    fn action(&self, pattern: &str, listener: Listener<ActionArgs>) {
        self.0.action(pattern, listener);
    }
    fn event(&self, name: &str, listener: Listener<EventArgs>) {
        self.0.event(name, listener);
    }
    fn command(&self, name: &str, listener: Listener<CommandArgs>) {
        self.0.command(name, listener);
    }
    fn error(&self, handler: Listener<SlackError>) {
        self.0.error(handler);
    }
    fn start(&self, _: Option<ListenOptions>) -> Call<()> {
        let done = Task::pending();
        done.settle(Ok(()));
        done
    }
    fn stop_receiver(&self) -> Option<Call<()>> {
        None
    }
}

struct Port;

impl ResponseFeedbackPort for Port {
    fn record_response(&self, _: &str, _: &str, _: ResponseAttribution) {}
    fn react(
        &self,
        kind: ReactionType,
        target: ReactionTarget,
        user: Option<&str>,
        _: ReactionSource,
    ) -> bool {
        let reference = target.message_ref.map(|r| r.to_string_lossy());
        log(format!(
            "react {} {} {} {}",
            kind.as_str(),
            quoted(&target.chat_id),
            reference.map_or("undefined".to_owned(), |r| quoted(&r)),
            user.unwrap_or("undefined")
        ));
        true
    }
}

async fn route(input: Value, clock: Clock) {
    let planned = Planned::new(clock);
    let identity = input.get("identity").cloned().unwrap_or_else(|| {
        obj([
            ("ok", Value::Bool(true)),
            ("user_id", text("UBOT")),
            ("bot_id", text("BBOT")),
        ])
    });
    let own = obj([("ok", Value::Bool(true)), ("user_id", text("UBOT"))]);
    for body in [identity, own] {
        let answer = obj([("body", text(&js(&body)))]);
        planned.answers.borrow_mut().push_back(answer);
    }
    let made: Rc<RefCell<Option<App>>> = Rc::default();
    let gates = Gates::default();
    let world = World::new(None, gates.clone(), clock);
    let (mut deps, _) = slack::deps(&Value::Undefined, world, gates);
    deps.app = {
        let (made, planned) = (made.clone(), planned.clone());
        Rc::new(move |options| {
            let environment = Environment::process(Rc::new(|| 0.5));
            let app = App::new(options, &environment, Rc::new(planned.clone()))?;
            *made.borrow_mut() = Some(app.clone());
            Ok(Rc::new(Unopened(app)) as Rc<dyn BoltApp>)
        })
    };
    let mut config = slack::config(&Value::Undefined);
    config.app_token = None;
    config.socket_mode = Some(false);
    config.allowed_workspaces = Some(vec!["T1".to_owned()]);
    config.allowed_user_ids = Some(vec!["U1".to_owned()]);
    let channel = SlackChannel::new(config, deps).unwrap();
    channel.on_message(Rc::new(|message: IncomingMessage| {
        Box::pin(async move {
            let optional = |v: &Option<String>| v.as_deref().map_or(Value::Null, text);
            log(format!(
                "handler {}",
                js(&array([
                    text(&message.chat_id),
                    optional(&message.conversation_id),
                    text(&message.user_id),
                    Value::String(message.text.clone()),
                    optional(&message.reply_to),
                    if message.timestamp.is_nan() {
                        text("NaN")
                    } else {
                        sb_replay::number(message.timestamp)
                    },
                    sb_replay::number(message.attachments.as_ref().map_or(0, Vec::len) as f64),
                ]))
            ));
            Ok(())
        })
    }));
    channel.set_feedback_handler(Some(Rc::new(Port)));
    channel.connect().await.unwrap();
    drain().await;
    let asking = channel.clone();
    let asker = channel.clone();
    let follows = flag(&input, "next");
    let asked = start(async move {
        let request = ConfirmationRequest {
            chat_id: "C1".to_owned(),
            user_id: None,
            question: "Go?".into(),
            options: vec!["Approve".into(), "Deny".into()],
            details: None,
        };
        asking.request_confirmation(request).await
    });
    drop(start(async move {
        let answer = asked.await.unwrap();
        // What the one who asked calls next, behind the update of the buttons.
        if follows {
            drop(start(
                async move { asker.start_streaming_message("C1").await },
            ));
        }
        // The call that follows goes out some ticks later in the original.
        set_immediate().await;
        log(format!("answer {answer}"));
    }));
    drain().await;
    // Of the start, only what nobody handled.
    let started = events();
    reset_events();
    let unhandled = started.iter().filter(|line| line.starts_with("unhandled"));
    unhandled.for_each(log);
    planned.plan(&input);
    let app = made.borrow().clone().unwrap();
    let fails = str_of(&input, "ackFails");
    for body in list(&input, "bodies") {
        let fails = fails.clone();
        let ack = Rc::new(move |response: Value| {
            let shown = match &response {
                Value::Undefined => "undefined".to_owned(),
                response => js(response),
            };
            log(format!("ack {shown}"));
            let done: Call<()> = Task::pending();
            done.settle(fails.clone().map_or(Ok(()), |m| Err(SlackError::new(m))));
            done
        });
        start(app.clone().process(body.clone(), ack)).react(|done| {
            log(match done {
                Ok(()) => "processed".to_owned(),
                Err(error) => format!("process err {error}"),
            });
        });
        drain().await;
    }
}

fn run(case: &Case) -> Outcome {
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
            "web" => web(input, clock).await,
            "route" => route(input, clock).await,
            other => panic!("unknown operation {other}"),
        }
    })
    .unwrap();
    Outcome::Ok(array(events().iter().map(|line| text(line))))
}

#[test]
fn replays_what_lies_under_the_channel() {
    init_logger();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-channels/W3-CH3");
    assert_replay(&folder.join("bolt.json"), run);
}
