//! Replays the scenarios recorded from the TypeScript original by
//! `rust/fixtures/sb-channels/W3-CH1/record.ts`; the stand-ins are the script's. One test, since
//! the logger's ring buffer is the process's.
#![allow(clippy::unwrap_used, clippy::string_slice)]

mod common;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::rc::Rc;

use common::*;
use sb_channels::channels::chunk_text::chunk_text;
use sb_channels::channels::cli::repl::CliChannel;
use sb_channels::channels::hub::hub_channel::{HubChannel, HubMember, Optional, OwnerStoreOption};
use sb_channels::channels::hub::owner_store::HubOwnerStore;
use sb_channels::channels::message_queue::{MessageQueue, MessageQueueOptions, QueueOrdering};
use sb_channels::channels::npm_check_command::{NpmCheckType, npm_check_invocation};
use sb_channels::channels::streaming_buffer::{Flush, StreamingBuffer, StreamingBufferOptions};
use sb_channels::channels::telegram::channel::{TelegramChannel, TelegramDeps, TelegramRateLimit};
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver,
    IChannelRichMessaging, IChannelSender, IChannelStreaming, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
use sb_contracts::learning::feedback::response_attribution::ResponseAttribution;
use sb_js::JsString;
use sb_js::json::Value;
use sb_net::utils::media_processor::DownloadedMedia;
use sb_replay::{Case, Outcome, assert_replay, to_number};
use sb_rt::{Hooks, Task, date_now, set_immediate, sleep, start, use_virtual_time};
use sb_security::security::auth::{AuthManager, AuthOptions};

/// Turns of the loop enough for everything that is ready, the stand-ins' answers included.
async fn drain() {
    for _ in 0..10 {
        set_immediate().await;
    }
}

/// A time since the start, without the error of a difference of two large numbers.
fn millis(ms: f64) -> f64 {
    (ms * 100.0).round() / 100.0
}

/// The recording's clock: what a scenario's time is counted from.
#[derive(Clone, Copy)]
struct Clock(f64);

impl Clock {
    fn since(self) -> f64 {
        millis(date_now() - self.0)
    }
}

async fn advance(ms: f64) {
    drain().await;
    // A timer's delay is a 32-bit number; a scenario may move the clock further.
    let mut left = ms;
    while left >= 1.0 {
        let step = left.min(f64::from(i32::MAX));
        sleep(step).await;
        left -= step;
    }
    drain().await;
}

/// `watch(name, promise)`: how it ends, one tick after it does.
fn watch<T: Clone + 'static>(
    name: impl Into<String>,
    promise: Task<Result<T, AppError>>,
    shown: impl Fn(T) -> String + 'static,
) {
    let name = name.into();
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

fn number(n: f64) -> String {
    js(&sb_replay::number(n))
}

// ─── pure functions ──────────────────────────────────────────────────────────

fn chunk(input: &Value) -> Outcome {
    let text = input.get("text").and_then(Value::as_str).unwrap().clone();
    match chunk_text(&text, num_of(input, "max").unwrap()) {
        Ok(parts) => Outcome::Ok(array(parts.into_iter().map(Value::String))),
        Err(e) => Outcome::error("RangeError", e.to_string()),
    }
}

fn npm(input: &Value) -> Outcome {
    let kind = if str_of(input, "type").unwrap() == "build" {
        NpmCheckType::Build
    } else {
        NpmCheckType::Test
    };
    let platform = str_of(input, "platform").unwrap();
    let got = npm_check_invocation(kind, Some(&platform));
    Outcome::Ok(obj([
        ("command", text(&got.command)),
        ("args", array(got.args.iter().map(|a| text(a)))),
        ("shell", Value::Bool(got.shell)),
    ]))
}

// ─── streaming buffer ────────────────────────────────────────────────────────

async fn buffer(input: Value, clock: Clock) {
    let gates = Gates::default();
    let flush = |label: &'static str| -> Flush {
        let gates = gates.clone();
        Rc::new(move |value: JsString| {
            log(format!(
                "{label} {} {}",
                number(clock.since()),
                quoted_js(&value)
            ));
            let value = value.to_string_lossy();
            let held = value.starts_with("slow").then(|| gates.wait(&value));
            Box::pin(async move {
                if value.starts_with("bad") {
                    return Err(error("flush failed"));
                }
                match held {
                    Some(held) => held.await.map_err(error),
                    None => Ok(()),
                }
            })
        })
    };
    let buffer = StreamingBuffer::new(StreamingBufferOptions {
        throttle_ms: num_of(&input, "throttle").unwrap(),
        on_flush: flush("flush"),
        on_finalize: flag(&input, "finalize").then(|| flush("final")),
        unref: true,
    });
    let mut n = 0;
    for step in list(&input, "steps") {
        let value = |key: &str| step.get(key).and_then(Value::as_str).cloned();
        if let Some(value) = value("update") {
            n += 1;
            watch(format!("update{n}"), start(buffer.update(value)), unit);
        } else if let Some(value) = value("finalize") {
            n += 1;
            watch(format!("finalize{n}"), start(buffer.finalize(value)), unit);
        } else if step.get("disconnect").is_some() {
            buffer.clear_on_disconnect();
        } else if let Some(name) = str_of(step, "release") {
            gates.release(&name, str_of(step, "fail"));
        } else if let Some(ms) = num_of(step, "advance") {
            advance(ms).await;
        }
        if step.get("now").is_none() {
            drain().await;
        }
    }
}

// ─── message queue ───────────────────────────────────────────────────────────

async fn queue(input: Value, clock: Clock) {
    let gates = Gates::default();
    let plans: HashMap<String, VecDeque<String>> = input
        .get("plans")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(item, plan)| {
                    let plan = plan.as_array().unwrap().iter();
                    let plan = plan.map(|p| p.as_str().unwrap().to_string_lossy());
                    (item.to_string_lossy(), plan.collect())
                })
                .collect()
        })
        .unwrap_or_default();
    let plans = RefCell::new(plans);
    let connected = Rc::new(Cell::new(true));
    let options = input.get("options").unwrap();
    // An option left out reads as `undefined`, which compares as NaN does.
    let or = |key: &str| num_of(options, key).unwrap_or(f64::NAN);
    let held = gates.clone();
    let q: MessageQueue<String, String> = MessageQueue::new(MessageQueueOptions {
        max_retries: or("maxRetries"),
        base_delay_ms: or("baseDelayMs"),
        max_delay_ms: num_of(options, "maxDelayMs"),
        batch_size: or("batchSize"),
        timeout_ms: num_of(options, "timeoutMs"),
        ordering: if str_of(options, "ordering").as_deref() == Some("priority") {
            QueueOrdering::Priority
        } else {
            QueueOrdering::Fifo
        },
        jitter: flag(options, "jitter"),
        skip_backed_off: flag(options, "skipBackedOff"),
        rate_limit_backoff_ms: or("rateLimitBackoffMs"),
        process_item: Rc::new(move |item: String| {
            let plan = plans
                .borrow_mut()
                .get_mut(&item)
                .and_then(VecDeque::pop_front)
                .unwrap_or_else(|| "ok".to_owned());
            log(format!("process {} {item} {plan}", number(clock.since())));
            let waiting = (plan == "hang").then(|| held.wait(&item));
            Box::pin(async move {
                if let Some(waiting) = waiting {
                    waiting.await.map_err(error)?;
                } else if plan != "ok" {
                    return Err(error(plan));
                }
                Ok(format!("sent {item}"))
            })
        }),
        is_rate_limit_error: Rc::new(|e: &AppError| e.message.starts_with("rate")),
        extract_retry_after: Rc::new(|e: &AppError| {
            let after = e.message.split(':').nth(1)?;
            Some(sb_js::number::to_number(after))
        }),
        is_connected: input.get("isConnected").is_some().then(|| {
            let connected = connected.clone();
            Rc::new(move || connected.get()) as Rc<dyn Fn() -> bool>
        }),
        random: Rc::new(|| 0.5),
    });
    for step in list(&input, "steps") {
        if let Some(item) = str_of(step, "enqueue") {
            let promise = q.enqueue(item.clone(), num_of(step, "priority").unwrap_or(0.0));
            watch(format!("item {item}"), promise, |sent| quoted(&sent));
        } else if step.get("process").is_some() {
            let done = q.process_queue();
            let done = start(async move {
                done.await;
                Ok::<(), AppError>(())
            });
            watch("process", done, unit);
        } else if let Some(ms) = num_of(step, "advance") {
            advance(ms).await;
        } else if let Some(name) = str_of(step, "release") {
            gates.release(&name, str_of(step, "fail"));
        } else if let Some(reason) = str_of(step, "rejectAll") {
            q.reject_all(&reason);
        } else if let Some(reason) = str_of(step, "rejectTimers") {
            q.reject_retry_timers(&reason);
        } else if step.get("disconnect").is_some() {
            connected.set(false);
        }
        if step.get("now").is_none() {
            drain().await;
        }
        let entries = q.entries().into_iter().map(|e| {
            let after = e.retry_after.get();
            array([
                text(&e.item),
                Value::Number(e.retries.get()),
                after.map_or(Value::Null, |at| Value::Number(millis(at - clock.0))),
            ])
        });
        log(format!(
            "state {} {} {}",
            q.size(),
            q.retry_timer_count(),
            js(&array(entries))
        ));
    }
}

// ─── owner store and hub ─────────────────────────────────────────────────────

/// The rows of the database, read by a connection of its own.
fn rows(path: &Path, clock: Clock) -> String {
    if !path.exists() {
        return "null".to_owned();
    }
    let db = sb_sqlite::Connection::open(path).unwrap();
    let mut statement = db
        .prepare("SELECT chat_id, channel_type, updated_at FROM hub_owners ORDER BY rowid")
        .unwrap();
    let found = statement
        .query_map([], |row| {
            Ok(array([
                text(&row.get::<_, String>(0)?),
                text(&row.get::<_, String>(1)?),
                Value::Number((row.get::<_, f64>(2)? - clock.0).round()),
            ]))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    js(&Value::Array(found))
}

async fn store(input: Value, clock: Clock) {
    let dir = sb_replay::TempDir::new().unwrap();
    let nested = Path::new(&dir.path()).join("nested");
    let path = nested.join("hub-owners.db");
    if let Some(legacy) = str_of(&input, "legacy") {
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(nested.join("hub-owners.json"), legacy).unwrap();
    }
    let schema = str_of(&input, "schema");
    if let Some(schema) = &schema {
        std::fs::create_dir_all(&nested).unwrap();
        let db = sb_sqlite::Connection::open(&path).unwrap();
        db.execute_batch(schema).unwrap();
    }
    let mut stores: HashMap<String, Rc<HubOwnerStore>> = HashMap::new();
    let mut open = |name: String| {
        let path = path.to_string_lossy().into_owned();
        stores
            .entry(name)
            .or_insert_with(|| Rc::new(HubOwnerStore::new(path)))
            .clone()
    };
    open("a".to_owned());
    for step in list(&input, "steps") {
        let store = open(str_of(step, "store").unwrap_or_else(|| "a".to_owned()));
        if step.get("bind").is_some() {
            let pair = list(step, "bind");
            let part = |i: usize| pair[i].as_str().unwrap().to_string_lossy();
            store.bind(&part(0), &part(1));
        } else if step.get("prune").is_some() {
            let pair = list(step, "prune");
            let gone = store.prune(clock.0 + to_number(&pair[0]), to_number(&pair[1]));
            log(format!("prune {gone}"));
        } else if step.get("load").is_some() {
            let found = store.load_entries().into_iter().map(|e| {
                array([
                    text(&e.chat_id),
                    text(&e.channel_type),
                    Value::Number((e.updated_at - clock.0).round()),
                ])
            });
            log(format!("load {}", js(&array(found))));
        } else if step.get("close").is_some() {
            store.close();
        } else if let Some(ms) = num_of(step, "advance") {
            advance(ms).await;
        }
    }
    if schema.is_none() {
        log(format!("rows {}", rows(&path, clock)));
    }
    mask(&dir.path());
    log(format!(
        "legacy {} {}",
        nested.join("hub-owners.json").exists(),
        nested.join("hub-owners.json.migrated").exists()
    ));
}

struct Member {
    name: String,
    spec: Value,
    handler: RefCell<Option<MessageHandler>>,
}

impl Member {
    fn has(&self, capability: &str) -> bool {
        list(&self.spec, "caps").iter().any(|c| {
            c.as_str()
                .is_some_and(|c| c.to_string_lossy() == capability)
        })
    }

    /// Logs a call and its arguments, at the time of the call.
    fn call(&self, name: &str, args: impl IntoIterator<Item = Value>) {
        log(format!("{}.{name} {}", self.name, js(&array(args))));
    }

    fn sends<'a>(&self, name: &str, args: impl IntoIterator<Item = Value>) -> Optional<'a> {
        if !self.has(name) {
            return None;
        }
        self.call(name, args);
        Some(Box::pin(async { Ok(()) }))
    }

    fn fails(&self, key: &str) -> Result<(), AppError> {
        str_of(&self.spec, key).map_or(Ok(()), |why| Err(error(why)))
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for Member {
    fn name(&self) -> String {
        self.name.clone()
    }
    async fn connect(&self) -> Result<(), AppError> {
        self.call("connect", []);
        self.fails("connectFails")
    }
    async fn disconnect(&self) -> Result<(), AppError> {
        self.call("disconnect", []);
        self.fails("disconnectFails")
    }
    fn is_healthy(&self) -> bool {
        !flag(&self.spec, "unhealthy")
    }
}

impl IChannelReceiver for Member {
    fn on_message(&self, handler: MessageHandler) {
        self.handler.replace(Some(handler));
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Member {
    async fn send_text(&self, chat_id: &str, value: &JsString) -> Result<(), AppError> {
        self.call("sendText", [text(chat_id), Value::String(value.clone())]);
        Ok(())
    }
    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.call(
            "sendMarkdown",
            [text(chat_id), Value::String(markdown.clone())],
        );
        Ok(())
    }
    fn send_system_message<'a>(&'a self, chat_id: &'a str, value: &'a JsString) -> Optional<'a> {
        self.sends(
            "sendSystemMessage",
            [text(chat_id), Value::String(value.clone())],
        )
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for Member {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        self.call(
            "requestConfirmation",
            [text(&req.chat_id), Value::String(req.question)],
        );
        Ok(JsString::from(format!("{}-yes", self.name).as_str()))
    }
}

impl Channel for Member {
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        self.has("requestConfirmation")
            .then_some(self as &dyn IChannelInteractive)
    }
}

impl IChannelAdapter for Member {
    fn claims_chat_id(&self, chat_id: &str) -> Option<bool> {
        let claims = str_of(&self.spec, "claims")?;
        Some(if claims == "digits" {
            !chat_id.is_empty() && chat_id.bytes().all(|b| b.is_ascii_digit())
        } else {
            chat_id.starts_with(&claims)
        })
    }
}

impl HubMember for Member {
    fn markdown_delivered<'a>(
        &'a self,
        chat_id: &'a str,
        markdown: &'a JsString,
    ) -> Optional<'a, bool> {
        if !self.has("sendMarkdownDelivered") {
            return None;
        }
        self.call(
            "sendMarkdownDelivered",
            [text(chat_id), Value::String(markdown.clone())],
        );
        Some(Box::pin(async { Ok(false) }))
    }
    fn typing_indicator<'a>(&'a self, chat_id: &'a str) -> Optional<'a> {
        self.sends("sendTypingIndicator", [text(chat_id)])
    }
    fn typing_stop(&self, chat_id: &str) {
        if self.has("sendTypingStop") {
            self.call("sendTypingStop", [text(chat_id)]);
        }
    }
    fn attachment<'a>(&'a self, chat_id: &'a str, attachment: Attachment) -> Optional<'a> {
        let file = obj([
            ("type", text(attachment.r#type.as_str())),
            ("name", Value::String(attachment.name.clone())),
        ]);
        self.sends("sendAttachment", [text(chat_id), file])
    }
    fn stream_start<'a>(&'a self, chat_id: &'a str) -> Optional<'a, Option<String>> {
        if !self.has("startStreamingMessage") {
            return None;
        }
        self.call("startStreamingMessage", [text(chat_id)]);
        let id = format!("{}-stream", self.name);
        Some(Box::pin(async { Ok(Some(id)) }))
    }
    fn stream_update<'a>(
        &'a self,
        chat_id: &'a str,
        stream_id: &'a str,
        accumulated_text: &'a JsString,
    ) -> Optional<'a> {
        let value = Value::String(accumulated_text.clone());
        self.sends(
            "updateStreamingMessage",
            [text(chat_id), text(stream_id), value],
        )
    }
    fn stream_finalize<'a>(
        &'a self,
        chat_id: &'a str,
        stream_id: &'a str,
        final_text: &'a JsString,
    ) -> Optional<'a> {
        let value = Value::String(final_text.clone());
        self.sends(
            "finalizeStreamingMessage",
            [text(chat_id), text(stream_id), value],
        )
    }
    fn edit_message<'a>(
        &'a self,
        chat_id: &'a str,
        message_id: &'a str,
        new_content: &'a JsString,
    ) -> Optional<'a> {
        let value = Value::String(new_content.clone());
        self.sends("editMessage", [text(chat_id), text(message_id), value])
    }
    fn broadcast_raw(&self, message: &JsString) {
        if self.has("broadcastRaw") {
            self.call("broadcastRaw", [Value::String(message.clone())]);
        }
    }
    fn broadcast_build_status<'a>(&'a self) -> Optional<'a> {
        self.sends("broadcastBuildStatus", [])
    }
}

struct Hub {
    members: Vec<Rc<Member>>,
    channel: HubChannel,
}

fn build_hub(
    specs: &[Value],
    memory: bool,
    path: &Path,
    stores: &mut Vec<Rc<HubOwnerStore>>,
) -> Result<Hub, AppError> {
    let members: Vec<Rc<Member>> = specs
        .iter()
        .map(|spec| {
            Rc::new(Member {
                name: str_of(spec, "name").unwrap(),
                spec: spec.clone(),
                handler: RefCell::default(),
            })
        })
        .collect();
    let option = if memory {
        OwnerStoreOption::None
    } else {
        let store = Rc::new(HubOwnerStore::new(path.to_string_lossy().into_owned()));
        stores.push(store.clone());
        OwnerStoreOption::Given(store)
    };
    let dynamic = members.iter().map(|m| m.clone() as Rc<dyn HubMember>);
    let channel = HubChannel::new(dynamic.collect(), option)?;
    channel.on_message(Rc::new(|msg: IncomingMessage| {
        log(format!(
            "handled {} {}",
            msg.channel_type.as_str(),
            msg.chat_id
        ));
        Box::pin(async move {
            if msg.chat_id.starts_with("boom") {
                Err(error("handler failed"))
            } else {
                Ok(())
            }
        })
    }));
    Ok(Hub { members, channel })
}

fn message(channel: &str, chat_id: &str) -> IncomingMessage {
    IncomingMessage {
        channel_type: ChannelType::from(channel),
        chat_id: chat_id.to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: "u".to_owned(),
        text: JsString::from("t"),
        attachments: None,
        reply_to: None,
        reply_token: None,
        timestamp: 0.0,
    }
}

async fn hub(input: Value, clock: Clock) {
    let dir = sb_replay::TempDir::new().unwrap();
    let path = Path::new(&dir.path()).join("hub-owners.db");
    let mut stores = Vec::new();
    let specs = list(&input, "members");
    let mut current = match build_hub(specs, flag(&input, "memory"), &path, &mut stores) {
        Ok(hub) => hub,
        Err(e) => {
            log(format!(
                "new err {} {}",
                e.message,
                e.code.unwrap_or_default()
            ));
            return;
        }
    };
    for step in list(&input, "steps") {
        let parts = list(step, "do");
        let op = parts[0].as_str().unwrap().to_string_lossy();
        let arg = |i: usize| {
            parts
                .get(i + 1)
                .and_then(Value::as_str)
                .map(|s| s.to_string_lossy())
                .unwrap_or_default()
        };
        let words = |i: usize| JsString::from(arg(i).as_str());
        let channel = current.channel.clone();
        let names = || {
            let owners = current.channel.owner_names();
            let pairs = owners.iter().map(|(a, b)| array([text(a), text(b)]));
            log(format!("owners {}", js(&array(pairs))));
        };
        match op.as_str() {
            "inbound" => {
                let member = current.members.iter().find(|m| m.name == arg(0)).unwrap();
                let handler = member.handler.borrow().clone().unwrap();
                watch("inbound", start(handler(message(&arg(0), &arg(1)))), unit);
            }
            "bindOwner" => log(format!(
                "bind {}",
                channel.bind_owner_name(&arg(0), &arg(1))
            )),
            "ownerOf" => log(format!("ownerOf {}", channel.owner_of(&arg(0)).name())),
            "claims" => log(format!("claims {}", channel.claims(&arg(0)))),
            "canConfirm" => log(format!("can {}", channel.can_request_confirmation(&arg(0)))),
            "names" => names(),
            "health" => {
                let health = channel.member_health().into_iter().map(|(name, healthy)| {
                    obj([("name", text(&name)), ("healthy", Value::Bool(healthy))])
                });
                log(format!(
                    "health {} {}",
                    channel.is_healthy(),
                    js(&array(health))
                ));
            }
            "advance" => advance(to_number(&parts[1])).await,
            "restart" => {
                let again = parts.get(1).and_then(Value::as_array).unwrap_or(specs);
                current = build_hub(again, false, &path, &mut stores).unwrap();
            }
            "rows" => log(format!("rows {}", rows(&path, clock))),
            "name" => log(format!("name {}", channel.name())),
            "typingStop" => channel.send_typing_stop(&arg(0)),
            "broadcastRaw" => channel.broadcast_raw(&words(0)),
            "connect" => {
                let done = start(async move { channel.connect().await });
                watch(op.clone(), done, unit);
            }
            "disconnect" => {
                let done = start(async move { channel.disconnect().await });
                watch(op.clone(), done, unit);
            }
            "sendText" => {
                let (chat, value) = (arg(0), words(1));
                let done = start(async move { channel.send_text(&chat, &value).await });
                watch(op.clone(), done, unit);
            }
            "sendMarkdown" => {
                let (chat, value) = (arg(0), words(1));
                let done = start(async move { channel.send_markdown(&chat, &value, None).await });
                watch(op.clone(), done, unit);
            }
            "sendMarkdownDelivered" => {
                let (chat, value) = (arg(0), words(1));
                let done =
                    start(async move { channel.markdown_delivered(&chat, &value).unwrap().await });
                watch(op.clone(), done, |sent| sent.to_string());
            }
            "sendSystemMessage" => {
                let (chat, value) = (arg(0), words(1));
                let done =
                    start(async move { channel.send_system_message(&chat, &value).unwrap().await });
                watch(op.clone(), done, unit);
            }
            "sendTypingIndicator" => {
                let chat = arg(0);
                let done = start(async move { channel.send_typing_indicator(&chat).await });
                watch(op.clone(), done, unit);
            }
            "sendAttachment" => {
                let chat = arg(0);
                let file = parts.get(2).unwrap();
                let attachment = Attachment {
                    r#type: AttachmentType::parse(&str_of(file, "type").unwrap()).unwrap(),
                    name: file.get("name").and_then(Value::as_str).unwrap().clone(),
                    url: str_of(file, "url"),
                    data: None,
                    mime_type: None,
                    size: num_of(file, "size"),
                };
                let done = start(async move { channel.send_attachment(&chat, attachment).await });
                watch(op.clone(), done, unit);
            }
            "startStreamingMessage" => {
                let chat = arg(0);
                let done = start(async move { channel.start_streaming_message(&chat).await });
                watch(op.clone(), done, |id| {
                    id.map_or_else(|| "undefined".to_owned(), |id| quoted(&id))
                });
            }
            "updateStreamingMessage" => {
                let (chat, stream, value) = (arg(0), arg(1), words(2));
                let done = start(async move {
                    channel
                        .update_streaming_message(&chat, &stream, &value)
                        .await
                });
                watch(op.clone(), done, unit);
            }
            "finalizeStreamingMessage" => {
                let (chat, stream, value) = (arg(0), arg(1), words(2));
                let done = start(async move {
                    channel
                        .finalize_streaming_message(&chat, &stream, &value)
                        .await
                });
                watch(op.clone(), done, unit);
            }
            "editMessage" => {
                let (chat, id, value) = (arg(0), arg(1), words(2));
                let done =
                    start(async move { channel.edit_message(&chat, &id, &value).unwrap().await });
                watch(op.clone(), done, unit);
            }
            "broadcastBuildStatus" => {
                let done = start(async move { channel.broadcast_build_status().unwrap().await });
                watch(op.clone(), done, unit);
            }
            "confirm" => {
                let request = ConfirmationRequest {
                    chat_id: arg(0),
                    user_id: None,
                    question: words(1),
                    options: vec![JsString::from("y")],
                    details: None,
                };
                let done = start(async move { channel.request_confirmation(request).await });
                watch(op.clone(), done, |chosen| quoted_js(&chosen));
            }
            other => panic!("unknown step {other}"),
        }
        if step.get("now").is_none() {
            drain().await;
        }
    }
    drain().await;
    stores.iter().for_each(|s| s.close());
}

// ─── CLI ─────────────────────────────────────────────────────────────────────

fn attribution(run_id: String) -> SendMarkdownOptions {
    SendMarkdownOptions {
        response_attribution: Some(ResponseAttribution {
            run_id: Some(run_id),
            ..ResponseAttribution::default()
        }),
    }
}

fn confirmation(chat_id: &str, parts: &[Value]) -> ConfirmationRequest {
    let words = |v: &Value| v.as_str().cloned();
    ConfirmationRequest {
        chat_id: chat_id.to_owned(),
        user_id: None,
        question: words(&parts[0]).unwrap(),
        options: parts[1]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(words)
            .collect(),
        details: parts.get(2).and_then(words),
    }
}

async fn cli(input: Value, _clock: Clock) {
    let gates = Gates::default();
    let terminal = Rc::new(FakeTerminal::default());
    let process = Rc::new(FakeProcess {
        listener: flag(&input, "listener"),
    });
    let channel = CliChannel::new(terminal.clone(), process);
    channel.set_feedback_handler(Some(Rc::new(Feedback {
        react: input.get("react").and_then(Value::as_bool).unwrap_or(true),
        mask_time: true,
    })));
    if !flag(&input, "noHandler") {
        let gates = gates.clone();
        channel.on_message(Rc::new(move |msg: IncomingMessage| {
            let full = msg.text.to_string_lossy();
            let shown = if msg.text.len() > 80 {
                msg.text.slice(-120, None)
            } else {
                msg.text.clone()
            };
            log(format!(
                "handler {}",
                js(&array([
                    text(msg.channel_type.as_str()),
                    text(&msg.chat_id),
                    text(&msg.user_id),
                    Value::String(shown),
                ]))
            ));
            let held = full.starts_with("slow").then(|| gates.wait(&full));
            Box::pin(async move {
                if let Some(held) = held {
                    held.await.map_err(error)
                } else if full.starts_with("boom") {
                    Err(error("handler failed"))
                } else {
                    Ok(())
                }
            })
        }));
    }
    for step in list(&input, "steps") {
        let parts = list(step, "do");
        let op = parts[0].as_str().unwrap().to_string_lossy();
        let words = |i: usize| {
            parts
                .get(i + 1)
                .and_then(Value::as_str)
                .cloned()
                .unwrap_or_default()
        };
        let channel = channel.clone();
        match op.as_str() {
            "connect" => {
                let done = start(async move { channel.connect().await });
                watch(op.clone(), done, unit);
            }
            "disconnect" => {
                let done = start(async move { channel.disconnect().await });
                watch(op.clone(), done, unit);
            }
            "line" => {
                let mut line = words(0).to_string_lossy();
                if let Some(times) = parts.get(2) {
                    line = line.repeat(to_number(times) as usize);
                }
                terminal.line(line);
            }
            "close" => terminal.closed(),
            "release" => gates.release(
                &words(0).to_string_lossy(),
                parts.get(2).map(|_| words(1).to_string_lossy()),
            ),
            "advance" => advance(to_number(&parts[1])).await,
            "healthy" => log(format!("healthy {}", channel.is_healthy())),
            "claims" => log(format!(
                "claims {}",
                channel.claims(&words(0).to_string_lossy())
            )),
            "sendText" => {
                let value = words(0);
                let done = start(async move { channel.send_text("cli-local", &value).await });
                watch(op.clone(), done, unit);
            }
            "sendMarkdown" => {
                let value = words(0);
                let options = parts
                    .get(2)
                    .map(|_| attribution(words(1).to_string_lossy()));
                let done =
                    start(async move { channel.send_markdown("cli-local", &value, options).await });
                watch(op.clone(), done, unit);
            }
            "confirm" => {
                let request = confirmation("cli-local", &parts[1..]);
                let name = format!("confirm {}", request.question.to_string_lossy());
                let done = start(async move {
                    channel
                        .interactive()
                        .unwrap()
                        .request_confirmation(request)
                        .await
                });
                watch(name, done, |chosen| quoted_js(&chosen));
            }
            "start" => {
                let done = start(async move {
                    let streaming = channel.streaming().unwrap();
                    streaming.start_streaming_message("cli-local").await
                });
                watch(op.clone(), done, |id| {
                    id.map_or_else(|| "undefined".to_owned(), |id| quoted(&id))
                });
            }
            "update" | "finalize" => {
                let (value, last) = (words(0), op == "finalize");
                let done = start(async move {
                    let streaming = channel.streaming().unwrap();
                    if last {
                        streaming
                            .finalize_streaming_message("cli-local", "cli-stream", &value)
                            .await
                    } else {
                        streaming
                            .update_streaming_message("cli-local", "cli-stream", &value)
                            .await
                    }
                });
                watch(op.clone(), done, unit);
            }
            other => panic!("unknown step {other}"),
        }
        if step.get("now").is_none() {
            drain().await;
        }
    }
    drain().await;
}

// ─── Telegram ────────────────────────────────────────────────────────────────

fn downloader(files: Value) -> sb_channels::channels::telegram::channel::Download {
    Rc::new(move |url: String| {
        log(format!("download {url}"));
        let path = url.split("/file/bot123:T/").nth(1).unwrap_or_default();
        let found = files.get(path).map(|spec| match str_of(spec, "fail") {
            Some(why) => Err(error(why)),
            None => {
                let data = unbase64(&str_of(spec, "data").unwrap());
                let size = num_of(spec, "size").unwrap_or(data.len() as f64);
                Ok(DownloadedMedia {
                    data,
                    mime_type: str_of(spec, "mimeType").unwrap(),
                    size,
                })
            }
        });
        Box::pin(async move {
            set_immediate().await;
            found.transpose()
        })
    })
}

/// A step's text: a string, or `[unit, times]`.
fn repeated(value: &Value) -> JsString {
    match value {
        Value::Array(pair) => {
            let unit = pair[0].as_str().unwrap().to_string_lossy();
            JsString::from(unit.repeat(to_number(&pair[1]) as usize).as_str())
        }
        other => other.as_str().cloned().unwrap_or_default(),
    }
}

fn telegram_handler(channel: TelegramChannel, gates: Gates) -> MessageHandler {
    let prompts = Rc::new(Cell::new(0));
    Rc::new(move |msg: IncomingMessage| {
        let files = msg.attachments.as_ref().map_or(Value::Null, |files| {
            array(files.iter().map(|f| {
                array([
                    text(f.r#type.as_str()),
                    Value::String(f.name.clone()),
                    f.mime_type.as_deref().map_or(Value::Undefined, text),
                    f.size.map_or(Value::Undefined, Value::Number),
                    text(&base64(f.data.as_deref().unwrap_or_default())),
                ])
            }))
        });
        let shown = if msg.text.len() > 80 {
            msg.text.slice(-120, None)
        } else {
            msg.text.clone()
        };
        log(format!(
            "handler {}",
            js(&array([
                text(msg.channel_type.as_str()),
                text(&msg.chat_id),
                text(&msg.user_id),
                Value::String(shown),
                msg.reply_to.as_deref().map_or(Value::Null, text),
                Value::Number(msg.timestamp),
                files,
            ]))
        ));
        let full = msg.text.to_string_lossy();
        let held = full.starts_with("slow").then(|| gates.wait(&full));
        let (channel, prompts) = (channel.clone(), prompts.clone());
        Box::pin(async move {
            if let Some(held) = held {
                held.await.map_err(error)?;
            }
            if let Some(why) = full.strip_prefix("boom") {
                let why = why.get(1..).filter(|w| !w.is_empty());
                return Err(error(why.unwrap_or("handler failed")));
            }
            if full.starts_with("ask") {
                let request = ConfirmationRequest {
                    chat_id: msg.chat_id.clone(),
                    user_id: Some(msg.user_id.clone()),
                    question: msg.text.clone(),
                    options: vec![JsString::from("Yes"), JsString::from("No")],
                    details: None,
                };
                let asking = channel.clone();
                // `await channel.requestConfirmation(...)`.
                let chosen = start(async move {
                    let interactive = asking.interactive().unwrap();
                    interactive.request_confirmation(request).await
                })
                .await?;
                prompts.set(prompts.get() + 1);
                log(format!(
                    "answer {} {}",
                    prompts.get(),
                    chosen.to_string_lossy()
                ));
            }
            Ok(())
        })
    })
}

async fn telegram(input: Value, _clock: Clock) {
    let gates = Gates::default();
    let api = FakeApi::new(
        input.get("responses"),
        input.get("paths").cloned().unwrap_or(Value::Null),
    );
    let files = input.get("files").cloned().unwrap_or(Value::Null);
    let ids = Cell::new(0);
    let deps = TelegramDeps {
        api: api.clone(),
        download: downloader(files),
        random_uuid: Rc::new(move || {
            ids.set(ids.get() + 1);
            format!("{:08}-0000-4000-8000-000000000000", ids.get())
        }),
    };
    let rate = input.get("rate");
    let limit = |key: &str| rate.and_then(|r| num_of(r, key));
    let channel = TelegramChannel::new(
        "123:T",
        Rc::new(AuthManager::new(&[123, 456], AuthOptions::default())),
        TelegramRateLimit {
            messages_per_minute: limit("messagesPerMinute"),
            messages_per_hour: limit("messagesPerHour"),
        },
        deps,
    )
    .unwrap();
    let feedback = (!flag(&input, "noFeedback")).then(|| {
        Rc::new(Feedback {
            react: input.get("react").and_then(Value::as_bool).unwrap_or(true),
            mask_time: false,
        }) as Rc<_>
    });
    channel.set_feedback_handler(feedback);
    if !flag(&input, "noHandler") {
        channel.on_message(telegram_handler(channel.clone(), gates.clone()));
    }
    for step in list(&input, "steps") {
        let parts = list(step, "do");
        let op = parts[0].as_str().unwrap().to_string_lossy();
        let part = |i: usize| parts.get(i + 1).cloned().unwrap_or(Value::Undefined);
        let chat = part(0)
            .as_str()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        let channel = channel.clone();
        match op.as_str() {
            "connect" => {
                let done = start(async move { channel.connect().await });
                watch(op.clone(), done, unit);
            }
            "disconnect" => {
                let done = start(async move { channel.disconnect().await });
                watch(op.clone(), done, unit);
            }
            "healthy" => log(format!("healthy {}", channel.is_healthy())),
            "claims" => log(format!("claims {chat} {}", channel.claims(&chat))),
            "push" => api.push(&parts[1..]),
            "release" => gates.release(&chat, part(1).as_str().map(|s| s.to_string_lossy())),
            "advance" => advance(to_number(&part(0))).await,
            "sendText" => {
                let value = repeated(&part(1));
                let done = start(async move { channel.send_text(&chat, &value).await });
                watch(op.clone(), done, unit);
            }
            "sendMarkdown" => {
                let value = repeated(&part(1));
                let options = part(2).as_str().map(|s| attribution(s.to_string_lossy()));
                let done =
                    start(async move { channel.send_markdown(&chat, &value, options).await });
                watch(op.clone(), done, unit);
            }
            "typing" => {
                let done = start(async move { channel.typing_indicator(&chat).unwrap().await });
                watch(op.clone(), done, unit);
            }
            "confirm" => {
                let request = ConfirmationRequest {
                    chat_id: chat.clone(),
                    user_id: part(3).as_str().map(|s| s.to_string_lossy()),
                    question: repeated(&part(1)),
                    options: part(2)
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter_map(|v| v.as_str().cloned())
                        .collect(),
                    details: part(4).as_str().cloned(),
                };
                let done = start(async move {
                    let interactive = channel.interactive().unwrap();
                    interactive.request_confirmation(request).await
                });
                watch(format!("confirm {chat}"), done, |chosen| quoted_js(&chosen));
            }
            "start" => {
                let done = start(async move {
                    let streaming = channel.streaming().unwrap();
                    streaming.start_streaming_message(&chat).await
                });
                watch(op.clone(), done, |id| {
                    id.map_or_else(|| "undefined".to_owned(), |id| quoted(&id))
                });
            }
            "update" | "finalize" => {
                let stream = part(1)
                    .as_str()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default();
                let (value, last) = (repeated(&part(2)), op == "finalize");
                let done = start(async move {
                    let streaming = channel.streaming().unwrap();
                    if last {
                        streaming
                            .finalize_streaming_message(&chat, &stream, &value)
                            .await
                    } else {
                        streaming
                            .update_streaming_message(&chat, &stream, &value)
                            .await
                    }
                });
                watch(op.clone(), done, unit);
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
        let clock = Clock(date_now());
        match op.as_str() {
            "buffer" => buffer(input, clock).await,
            "queue" => queue(input, clock).await,
            "store" => store(input, clock).await,
            "hub" => hub(input, clock).await,
            "cli" => cli(input, clock).await,
            "telegram" => telegram(input, clock).await,
            other => panic!("unknown operation {other}"),
        }
        drain().await;
    })
    .unwrap();
    Outcome::Ok(array(events().iter().map(|line| text(line))))
}

fn run(case: &Case) -> Outcome {
    match case.op.as_str() {
        "chunk" => chunk(&case.input),
        "npm" => npm(&case.input),
        _ => scenario(case),
    }
}

#[test]
fn replays_the_recorded_channels() {
    init_logger();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-channels/W3-CH1");
    assert_replay(&folder.join("scenarios.json"), run);
    // Inputs drawn after the port was written (`SB_SEED=918273`).
    assert_replay(&folder.join("heldout.json"), run);
    // Attachment names with half a surrogate pair, and file paths of every type (`record-names.ts`).
    assert_replay(&folder.join("names.json"), run);
}
