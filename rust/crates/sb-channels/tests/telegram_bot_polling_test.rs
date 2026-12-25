//! `channels/telegram/bot.polling.test.ts`: the channel under the port's real long-polling
//! loop, with only the Bot API faked.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::telegram::*;
use common::*;
use sb_channels::channels::telegram::channel::TelegramChannel;
use sb_channels::channels::telegram::client::{ApiError, BotApi};
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver,
};
use sb_contracts::channels::channel_messages_interface::IncomingMessage;
use sb_js::json::{Object, Value};
use sb_js::{JsString, len16};
use sb_rt::{AbortSignal, date_now, set_immediate, sleep};

const USER: f64 = 123.0;

fn number(n: f64) -> Value {
    Value::Number(n)
}

fn user() -> Value {
    obj([
        ("id", number(USER)),
        ("is_bot", Value::Bool(false)),
        ("first_name", text("Okan")),
    ])
}

fn chat(id: f64) -> Value {
    obj([
        ("id", number(id)),
        ("type", text("private")),
        ("first_name", text("Okan")),
    ])
}

/// A Bot API server in miniature: `getUpdates` returns the queued updates at or after
/// `offset`, and `deleteWebhook` with `drop_pending_updates` throws the queue away.
#[derive(Default)]
struct FakeTelegram {
    queue: RefCell<Vec<Value>>,
    calls: RefCell<Vec<(String, Value)>>,
    next_update: Cell<f64>,
    next_message: Cell<f64>,
}

impl FakeTelegram {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            next_update: Cell::new(1.0),
            next_message: Cell::new(100.0),
            ..Self::default()
        })
    }

    fn message_id(&self) -> Value {
        number(self.next_message.replace(self.next_message.get() + 1.0))
    }

    fn push(&self, key: &str, value: Value) {
        let id = self.next_update.replace(self.next_update.get() + 1.0);
        let mut update = Object::new();
        update.insert("update_id", number(id));
        update.insert(key, value);
        self.queue.borrow_mut().push(Value::Object(update));
    }

    fn send_text(&self, chat_id: f64, line: &str) {
        let mut message = Object::new();
        message.insert("message_id", self.message_id());
        message.insert("date", number((date_now() / 1000.0).floor()));
        message.insert("chat", chat(chat_id));
        message.insert("from", user());
        message.insert("text", text(line));
        if line.starts_with('/') {
            let length = len16(line.split(' ').next().unwrap());
            let entity = obj([
                ("type", text("bot_command")),
                ("offset", number(0.0)),
                ("length", number(length as f64)),
            ]);
            message.insert("entities", array([entity]));
        }
        self.push("message", Value::Object(message));
    }

    fn click(&self, chat_id: f64, data: &str) {
        let id = format!("cb-{}", self.next_update.get());
        let message = obj([
            ("message_id", number(1.0)),
            ("date", number((date_now() / 1000.0).floor())),
            ("chat", chat(chat_id)),
            ("text", text("Run it?")),
        ]);
        self.push(
            "callback_query",
            obj([
                ("id", text(&id)),
                ("from", user()),
                ("chat_instance", text("ci")),
                ("data", text(data)),
                ("message", message),
            ]),
        );
    }

    fn of(&self, method: &str) -> Vec<Value> {
        self.calls
            .borrow()
            .iter()
            .filter(|(m, _)| m == method)
            .map(|(_, p)| p.clone())
            .collect()
    }

    /// The `callback_data` of each button on the keyboards sent to the chat.
    fn buttons(&self, chat_id: f64) -> Vec<String> {
        self.of("sendMessage")
            .iter()
            .filter(|p| num_of(p, "chat_id") == Some(chat_id))
            .filter_map(|p| p.get("reply_markup"))
            .flat_map(|markup| list(markup, "inline_keyboard").to_vec())
            .flat_map(|row| row.as_array().unwrap().to_vec())
            .map(|b| str_of(&b, "callback_data").unwrap())
            .collect()
    }

    /// True once a `getUpdates` offset has confirmed every queued update.
    fn fetched_all(&self) -> bool {
        self.of("getUpdates")
            .iter()
            .any(|p| num_of(p, "offset").unwrap_or(0.0) >= self.next_update.get())
    }

    fn answered_callbacks(&self) -> Vec<String> {
        self.of("answerCallbackQuery")
            .iter()
            .map(|p| str_of(p, "text").unwrap())
            .collect()
    }
}

#[async_trait::async_trait(?Send)]
impl BotApi for FakeTelegram {
    async fn call(
        &self,
        method: &str,
        payload: Object,
        _signal: Option<AbortSignal>,
    ) -> Result<Value, ApiError> {
        let payload = Value::Object(payload);
        self.calls
            .borrow_mut()
            .push((method.to_owned(), payload.clone()));
        set_immediate().await;
        Ok(match method {
            "getMe" => me(),
            "deleteWebhook" => {
                if flag(&payload, "drop_pending_updates") {
                    self.queue.borrow_mut().clear();
                }
                Value::Bool(true)
            }
            "getUpdates" => {
                let offset = num_of(&payload, "offset").unwrap_or(0.0);
                let limit = num_of(&payload, "limit").unwrap_or(100.0) as usize;
                let ready: Vec<Value> = self
                    .queue
                    .borrow()
                    .iter()
                    .filter(|u| num_of(u, "update_id").unwrap() >= offset)
                    .take(limit)
                    .cloned()
                    .collect();
                // Long poll, shortened: an empty answer after a beat, like a timeout.
                if ready.is_empty() {
                    sleep(5.0).await;
                }
                Value::Array(ready)
            }
            "sendMessage" => obj([
                ("message_id", self.message_id()),
                ("date", number((date_now() / 1000.0).floor())),
                ("chat", chat(num_of(&payload, "chat_id").unwrap())),
                ("text", payload.get("text").cloned().unwrap()),
            ]),
            _ => Value::Bool(true),
        })
    }
}

/// `vi.waitFor(..., { timeout: 2_000 })`.
async fn wait_for(what: &str, done: impl Fn() -> bool) {
    for _ in 0..400 {
        if done() {
            return;
        }
        sleep(5.0).await;
    }
    panic!("never happened: {what}");
}

fn channel_on(server: &Rc<FakeTelegram>) -> TelegramChannel {
    channel_with(server.clone(), &[123], |_| None)
}

type Lines = Rc<RefCell<Vec<String>>>;

async fn confirm(channel: &TelegramChannel, msg: IncomingMessage, question: String) -> String {
    channel
        .request_confirmation(ConfirmationRequest {
            chat_id: msg.chat_id,
            user_id: Some(msg.user_id),
            question: JsString::from(question.as_str()),
            options: vec![JsString::from("Yes"), JsString::from("No")],
            details: None,
        })
        .await
        .unwrap()
        .to_string_lossy()
}

#[test]
fn a_handler_that_awaits_a_confirmation_receives_the_click_run_is_approved_not_command_cancelled_after_2_minutes()
 {
    run_virtual(async {
        let server = FakeTelegram::new();
        let channel = channel_on(&server);
        let answers = Lines::default();
        let (kept, asking) = (answers.clone(), channel.clone());
        channel.on_message(Rc::new(move |msg| {
            let (kept, asking) = (kept.clone(), asking.clone());
            Box::pin(async move {
                let line = msg.text.to_string_lossy();
                let command: String = line.chars().skip(5).collect();
                let question = format!("Run `{command}`?");
                let answer = confirm(&asking, msg, question).await;
                kept.borrow_mut().push(answer);
                Ok(())
            })
        }));

        channel.connect().await.unwrap();
        server.send_text(42.0, "/run dotnet build");
        wait_for("the buttons", || server.buttons(42.0).len() == 2).await;

        server.click(42.0, &server.buttons(42.0)[0]);
        wait_for("the answer", || *answers.borrow() == ["Yes"]).await;
        assert_eq!(server.answered_callbacks(), ["Selected: Yes"]);
        channel.disconnect().await.unwrap();
    });
}

/// A handler that keeps each line and puts a prompt for a `/run`, noting `after` it.
fn prompting(channel: &TelegramChannel, routed: &Lines, with_chat: bool, note: bool) {
    let (kept, asking) = (routed.clone(), channel.clone());
    channel.on_message(Rc::new(move |msg| {
        let (kept, asking) = (kept.clone(), asking.clone());
        Box::pin(async move {
            let line = msg.text.to_string_lossy();
            kept.borrow_mut().push(if with_chat {
                format!("{}:{line}", msg.chat_id)
            } else {
                line.clone()
            });
            if line.starts_with("/run") {
                confirm(&asking, msg, "Run?".to_owned()).await;
                if note {
                    kept.borrow_mut().push("approved".to_owned());
                }
            }
            Ok(())
        })
    }));
}

#[test]
fn a_confirmation_pending_in_one_chat_does_not_stall_every_other_chat() {
    run_virtual(async {
        let server = FakeTelegram::new();
        let channel = channel_on(&server);
        let routed = Lines::default();
        prompting(&channel, &routed, true, false);

        channel.connect().await.unwrap();
        server.send_text(42.0, "/run dotnet build");
        wait_for("the buttons", || server.buttons(42.0).len() == 2).await;

        server.send_text(43.0, "kampanya devam");
        wait_for("the other chat", || {
            routed.borrow().contains(&"43:kampanya devam".to_owned())
        })
        .await;
        channel.disconnect().await.unwrap();
    });
}

#[test]
fn keeps_one_chats_messages_in_the_order_they_were_sent_while_its_prompt_waits() {
    run_virtual(async {
        let server = FakeTelegram::new();
        let channel = channel_on(&server);
        let routed = Lines::default();
        prompting(&channel, &routed, false, true);

        channel.connect().await.unwrap();
        server.send_text(42.0, "/run dotnet build");
        wait_for("the buttons", || server.buttons(42.0).len() == 2).await;
        server.send_text(42.0, "and then the tests");
        // The second message is fetched, but waits for the first to finish routing.
        wait_for("the fetch", || server.fetched_all()).await;
        assert_eq!(*routed.borrow(), ["/run dotnet build"]);

        server.click(42.0, &server.buttons(42.0)[0]);
        wait_for("the order", || {
            *routed.borrow() == ["/run dotnet build", "approved", "and then the tests"]
        })
        .await;
        channel.disconnect().await.unwrap();
    });
}

#[test]
fn a_message_sent_while_the_daemon_was_down_is_delivered_on_connect_not_deleted() {
    run_virtual(async {
        let server = FakeTelegram::new();
        let channel = channel_on(&server);
        let routed = Lines::default();
        prompting(&channel, &routed, false, false);

        server.send_text(42.0, "kampanya devam");
        channel.connect().await.unwrap();

        wait_for("the message", || *routed.borrow() == ["kampanya devam"]).await;
        let webhook = server.of("deleteWebhook");
        assert!(!flag(&webhook[0], "drop_pending_updates"));
        channel.disconnect().await.unwrap();
    });
}

#[test]
fn answers_a_click_on_a_prompt_that_is_no_longer_pending_instead_of_leaving_it_spinning() {
    run_virtual(async {
        let server = FakeTelegram::new();
        let channel = channel_on(&server);
        channel.on_message(Rc::new(|_| Box::pin(async { Ok(()) })));
        channel.connect().await.unwrap();

        // A prompt from before a restart, or one that already timed out.
        server.click(42.0, "confirm_0123456789ab:0");
        wait_for("the answer", || server.answered_callbacks().len() == 1).await;
        assert!(
            server.answered_callbacks()[0]
                .to_lowercase()
                .contains("no longer")
        );
        channel.disconnect().await.unwrap();
    });
}
