//! Inbound: who may speak, which handler takes an update, and one chat's messages in order.

use std::future::Future;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_messages_interface::{
    ChannelType, IncomingMessage, limit_incoming_text,
};
use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_log::Level;
use sb_rt::{date_now, start, yield_now};
use sb_values::utils::error_messages::{Thrown, classify_error_message};

use super::channel::{Tail, TelegramChannel, log};
use super::client::readable;
use super::media::MediaKind;
use super::outbound::{chat_number, string};
use super::polling::object;

const NOT_AUTHORIZED: &str =
    "You are not authorized to use Strada Brain. Contact the administrator.";

const WELCOME: &str = "Welcome to *Strada Brain* - Your AI-powered Unity development assistant.\n\n\
Send me any message to start working with your Strada.Core project.\n\n\
Commands:\n\
/campaign - Measured build status (milestones, attempts, time box, guardian)\n\
/measure - Delivery-gate measurement of the project right now\n\
/status - Active tasks\n\
/autonomous - Toggle autonomous mode\n\
/model - Provider routing\n\
/help - Full command list";

const HELP: &str = "*Strada Brain Help*\n\n\
I can help you with your Unity/Strada.Core project:\n\n\
- Analyze project architecture\n\
- Create modules, systems, components\n\
- Show DI dependency graphs\n\
- Trace EventBus message flow\n\
- Generate Strada-convention code\n\
- Read and modify source files\n\
- Build a whole game from a GDD (share the document or the idea; `/campaign` shows the measured status)\n\n\
Just describe what you need in natural language!";

/// `String(value)` of a JSON value from Telegram.
pub(super) fn text_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.to_string_lossy(),
        Value::Number(n) => number_to_string(*n),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_owned(),
        Value::Undefined => "undefined".to_owned(),
        Value::Array(items) => items.iter().map(text_of).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

/// `value?.toString()`.
pub(super) fn truthy_text(value: &Value) -> Option<String> {
    (!matches!(value, Value::Null | Value::Undefined)).then(|| text_of(value))
}

fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|v| !matches!(v, Value::Null | Value::Undefined))
}

/// grammY's `Context` over one update.
#[derive(Clone)]
pub(super) struct Ctx {
    pub update: Rc<Value>,
    /// What followed a command.
    pub matched: Option<String>,
}

impl Ctx {
    fn part(&self, key: &str) -> Option<&Value> {
        present(self.update.get(key))
    }

    /// `ctx.message`.
    pub fn message(&self) -> Option<&Value> {
        self.part("message")
    }

    /// `ctx.msg`.
    fn msg(&self) -> Option<&Value> {
        [
            "message",
            "edited_message",
            "channel_post",
            "edited_channel_post",
            "business_message",
            "edited_business_message",
        ]
        .into_iter()
        .find_map(|key| self.part(key))
        .or_else(|| present(self.part("callback_query")?.get("message")))
    }

    fn chat_id(&self) -> Option<&Value> {
        let chat = self
            .msg()
            .or_else(|| {
                [
                    "deleted_business_messages",
                    "message_reaction",
                    "message_reaction_count",
                    "my_chat_member",
                    "chat_member",
                    "chat_join_request",
                    "chat_boost",
                    "removed_chat_boost",
                ]
                .into_iter()
                .find_map(|key| self.part(key))
            })
            .and_then(|holder| present(holder.get("chat")));
        present(chat.and_then(|c| c.get("id")))
    }

    /// `String(ctx.chat?.id ?? "")`.
    pub fn chat_id_text(&self) -> String {
        self.chat_id().map(text_of).unwrap_or_default()
    }

    fn sender(&self) -> Option<&Value> {
        let boost = self
            .part("chat_boost")
            .and_then(|b| present(b.get("boost")))
            .or_else(|| self.part("removed_chat_boost"));
        let direct = self
            .part("business_connection")
            .or_else(|| self.part("message_reaction"))
            .or_else(|| present(boost?.get("source")));
        if let Some(user) = present(direct.and_then(|d| d.get("user"))) {
            return Some(user);
        }
        let holder = self
            .part("callback_query")
            .or_else(|| self.msg())
            .or_else(|| {
                [
                    "inline_query",
                    "chosen_inline_result",
                    "shipping_query",
                    "pre_checkout_query",
                    "my_chat_member",
                    "chat_member",
                    "chat_join_request",
                    "purchased_paid_media",
                ]
                .into_iter()
                .find_map(|key| self.part(key))
            })?;
        present(holder.get("from"))
    }

    /// `ctx.from?.id`.
    pub fn sender_id(&self) -> Option<f64> {
        self.sender()?.get("id")?.as_number()
    }

    /// `String(ctx.from?.id ?? "")`.
    pub fn sender_id_text(&self) -> String {
        self.sender()
            .and_then(|f| present(f.get("id")))
            .map(text_of)
            .unwrap_or_default()
    }

    /// `new Date((ctx.message?.date ?? now in seconds) * 1000)`.
    pub fn timestamp(&self) -> f64 {
        let seconds = self
            .message()
            .and_then(|m| present(m.get("date")))
            .and_then(Value::as_number)
            .unwrap_or_else(|| (date_now() / 1000.0).floor());
        seconds * 1000.0
    }
}

/// Whether the message's entities hold `/name` at its start; returns what follows it.
fn command(ctx: &Ctx, name: &str, username: &Value) -> Result<Option<String>, AppError> {
    let msg = ctx
        .message()
        .or_else(|| present(ctx.update.get("channel_post")));
    let entities = msg
        .and_then(|m| m.get("entities"))
        .and_then(Value::as_array);
    let (Some(msg), Some(entities)) = (msg, entities) else {
        return Ok(None);
    };
    let text = present(msg.get("text")).or_else(|| msg.get("caption"));
    for entity in entities {
        let is_command = entity
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| t.to_string_lossy() == "bot_command");
        if !is_command || entity.get("offset").and_then(Value::as_number) != Some(0.0) {
            continue;
        }
        readable(text.unwrap_or(&Value::Undefined), "substring")?;
        let units = text
            .and_then(Value::as_str)
            .map_or(&[][..], JsString::units);
        let slice = |from: usize, to: usize| {
            let to = to.min(units.len());
            String::from_utf16_lossy(units.get(from.min(to)..to).unwrap_or_default())
        };
        let length = entity
            .get("length")
            .and_then(Value::as_number)
            .unwrap_or(0.0) as usize;
        let typed = slice(1, length);
        let matched = typed == name
            || match typed.split_once('@') {
                Some((cmd, target)) => {
                    readable(username, "toLowerCase")?;
                    let username = sb_js::to_lower_case(&text_of(username));
                    cmd == name && sb_js::to_lower_case(target) == username
                }
                None => false,
            };
        if matched {
            let after = slice(sb_js::len16(&typed) + 1, units.len());
            return Ok(Some(sb_js::trim_start(&after).to_owned()));
        }
    }
    Ok(None)
}

impl TelegramChannel {
    pub(super) fn allowed(&self, user_id: f64) -> Result<bool, AppError> {
        // An id that is no integer is on no list.
        let id = if user_id.fract() == 0.0 {
            user_id as i64
        } else {
            i64::MIN
        };
        self.0
            .auth
            .is_telegram_user_allowed(id)
            .map_err(|e| AppError::new(e.to_string()))
    }

    /// `ctx.reply(text, other)`.
    pub(super) async fn reply(
        &self,
        ctx: &Ctx,
        text: &str,
        parse_mode: Option<&str>,
    ) -> Result<(), AppError> {
        self.reply_text(ctx, &JsString::from(text), parse_mode)
            .await
    }

    async fn reply_text(
        &self,
        ctx: &Ctx,
        text: &JsString,
        parse_mode: Option<&str>,
    ) -> Result<(), AppError> {
        let business = ctx.part("business_connection");
        let chat = ctx
            .chat_id()
            .or_else(|| present(business.and_then(|b| b.get("user_chat_id"))));
        let Some(chat) = chat else {
            return Err(AppError::new(
                "Missing information for API call to sendMessage",
            ));
        };
        let msg = ctx.msg();
        let mut payload: Object = object([("chat_id", chat.clone()), ("text", string(text))]);
        let connection = present(msg.and_then(|m| m.get("business_connection_id")))
            .or_else(|| present(business.and_then(|b| b.get("id"))))
            .or_else(|| {
                present(
                    ctx.part("deleted_business_messages")
                        .and_then(|d| d.get("business_connection_id")),
                )
            });
        if let Some(connection) = connection {
            payload.insert("business_connection_id", connection.clone());
        }
        if let Some(msg) = msg
            && matches!(msg.get("is_topic_message"), Some(Value::Bool(true)))
            && let Some(thread) = present(msg.get("message_thread_id"))
        {
            payload.insert("message_thread_id", thread.clone());
        }
        let topic = present(msg.and_then(|m| m.get("direct_messages_topic")))
            .and_then(|t| present(t.get("topic_id")));
        if let Some(topic) = topic {
            payload.insert("direct_messages_topic_id", topic.clone());
        }
        if let Some(mode) = parse_mode {
            payload.insert("parse_mode", Value::from(mode));
        }
        self.api().call("sendMessage", payload, None).await?;
        Ok(())
    }

    pub(super) fn setup_handlers(&self) {
        let (on_update, on_error) = (
            Rc::downgrade(&self.0),
            Rc::new(|error: &AppError| {
                let message = format!("{} in middleware: {}", error.name, error.message);
                let _ = log(
                    Level::Error,
                    "Telegram bot error",
                    [("error", message.into())],
                );
            }),
        );
        self.0.bot.set_handlers(
            Rc::new(move |update| {
                let inner = on_update.upgrade();
                Box::pin(async move {
                    match inner {
                        Some(inner) => TelegramChannel(inner).handle_update(update).await,
                        None => Ok(()),
                    }
                })
            }),
            on_error,
        );
    }

    /// The middleware and then the first handler whose filter takes the update.
    pub fn handle_update(
        &self,
        update: Rc<Value>,
    ) -> impl Future<Output = Result<(), AppError>> + use<> {
        let this = self.clone();
        async move {
            let mut ctx = Ctx {
                update,
                matched: None,
            };
            // Unauthorized users are stopped here.
            let user_id = match ctx.sender_id() {
                Some(id) if id != 0.0 && !id.is_nan() => id,
                _ => return Ok(()),
            };
            if !this.allowed(user_id)? {
                return this.reply(&ctx, NOT_AUTHORIZED, None).await;
            }

            let clicked =
                present(ctx.update.get("callback_query")).and_then(|q| present(q.get("data")));
            if clicked.is_some() {
                start({
                    let (this, ctx) = (this.clone(), ctx.clone());
                    async move { this.answer_click(ctx).await }
                })
                .await;
                return Ok(());
            }
            let username = this.0.bot.username();
            if command(&ctx, "start", &username)?.is_some() {
                return this.reply(&ctx, WELCOME, Some("Markdown")).await;
            }
            if command(&ctx, "help", &username)?.is_some() {
                let channel = this.clone();
                this.route_in_chat_order(&ctx.clone(), "help", move || async move {
                    channel.reply(&ctx, HELP, Some("Markdown")).await?;
                    // The full command list lives in the shared command handler.
                    start({
                        let channel = channel.clone();
                        async move { channel.route_message(ctx).await }
                    })
                    .await
                });
                return Ok(());
            }
            if let Some(rest) = command(&ctx, "feedback", &username)? {
                ctx.matched = Some(rest);
                return this.feedback(ctx).await;
            }

            let Some(message) = ctx.message() else {
                return Ok(());
            };
            let kind = [
                ("photo", MediaKind::Image),
                ("document", MediaKind::Document),
                ("video", MediaKind::Video),
                ("voice", MediaKind::Audio),
                ("audio", MediaKind::Audio),
            ]
            .into_iter()
            .find(|(field, _)| present(message.get(field)).is_some())
            .map(|(_, kind)| kind);
            if let Some(kind) = kind {
                let channel = this.clone();
                this.route_in_chat_order(&ctx.clone(), kind.name(), move || async move {
                    channel.route_media(ctx, kind).await
                });
            } else if present(message.get("text")).is_some() {
                let channel = this.clone();
                this.route_in_chat_order(&ctx.clone(), "text", move || async move {
                    channel.route_message(ctx).await
                });
            }
            Ok(())
        }
    }

    async fn feedback(&self, ctx: Ctx) -> Result<(), AppError> {
        let port = self.0.state.borrow().feedback_port.clone();
        let Some(port) = port else {
            return self
                .reply(&ctx, "Feedback is not available at this time.", None)
                .await;
        };
        let chat_id = ctx.chat_id_text();
        let user_id = ctx.sender_id_text();
        let arg = sb_js::to_lower_case(sb_js::trim(ctx.matched.as_deref().unwrap_or_default()));
        let feedback = match arg.as_str() {
            "up" | "thumbs_up" => ReactionType::ThumbsUp,
            "down" | "thumbs_down" => ReactionType::ThumbsDown,
            _ => {
                return self
                    .reply(&ctx, "Usage: /feedback up or /feedback down", None)
                    .await;
            }
        };
        // As a reply to one of the bot's messages it judges that one; alone, the last one.
        let message_ref = ctx
            .message()
            .and_then(|m| m.get("reply_to_message"))
            .and_then(|r| r.get("message_id"))
            .map(text_of);
        let thumbs_up = matches!(feedback, ReactionType::ThumbsUp);
        let target = ReactionTarget {
            chat_id,
            message_ref: message_ref.map(Into::into),
        };
        if !port.react(feedback, target, Some(&user_id), ReactionSource::Button) {
            return self
                .reply(&ctx, "No recent response to give feedback on.", None)
                .await;
        }
        let thanks = if thumbs_up {
            "Thanks for the positive feedback!"
        } else {
            "Thanks for the feedback. I'll try to improve."
        };
        self.reply(&ctx, thanks, None).await
    }

    /// Runs one message's routing after the chat's earlier ones, and returns at once: the poll
    /// loop fetches nothing while a handler of its own is running, a click included.
    fn route_in_chat_order<F>(
        &self,
        ctx: &Ctx,
        label: &'static str,
        route: impl FnOnce() -> F + 'static,
    ) where
        F: Future<Output = Result<(), AppError>> + 'static,
    {
        let chat_id = ctx.chat_id_text();
        let (previous, id) = {
            let mut state = self.0.state.borrow_mut();
            state.last_tail += 1;
            let previous = state
                .inbound_chains
                .get(&chat_id)
                .map(|t| t.settled.clone());
            (previous, state.last_tail)
        };
        let routed = start(async move {
            match previous {
                Some(previous) => previous.await,
                None => yield_now().await,
            }
            start(route()).await
        });
        let settled = start(async move {
            if let Err(error) = routed.await {
                let _ = log(
                    Level::Error,
                    format!("Telegram {label} handler error"),
                    [("error", error.message.into())],
                );
            }
        });
        let tail = Tail {
            id,
            settled: settled.clone(),
        };
        self.0
            .state
            .borrow_mut()
            .inbound_chains
            .insert(chat_id.clone(), tail);
        let this = self.clone();
        let _ = start(async move {
            settled.await;
            let mut state = this.0.state.borrow_mut();
            if state
                .inbound_chains
                .get(&chat_id)
                .is_some_and(|t| t.id == id)
            {
                state.inbound_chains.remove(&chat_id);
            }
        });
    }

    /// Whether the user is within the rate limit; says so to one who is not.
    pub(super) async fn within_rate(&self, ctx: &Ctx, user_id: &str) -> Result<bool, AppError> {
        let rate = self
            .0
            .limiter
            .check_message_rate(user_id)
            .map_err(|e| AppError::new(e.message.to_string()))?;
        if rate.allowed {
            return Ok(true);
        }
        let reason = rate
            .reason
            .map_or(Value::Undefined, |r| Value::from(r.as_str()));
        log(
            Level::Warn,
            "Telegram: rate limited",
            [("userId", user_id.into()), ("reason", reason.into())],
        )?;
        self.reply(
            ctx,
            "You have sent too many messages. Please wait before trying again.",
            None,
        )
        .await?;
        Ok(false)
    }

    /// Shows the typing indicator and hands the message over; a failure is told to the chat.
    pub(super) async fn deliver(
        &self,
        ctx: &Ctx,
        message: IncomingMessage,
        media: bool,
    ) -> Result<(), AppError> {
        let chat_id = message.chat_id.clone();
        let handled = async {
            let payload = object([
                ("chat_id", chat_number(&chat_id)),
                ("action", Value::from("typing")),
            ]);
            self.api().call("sendChatAction", payload, None).await?;
            let handler = self.0.state.borrow().handler.clone();
            match handler {
                Some(handler) => start(handler(message)).await,
                None => Err(AppError::new("this.handler is not a function")),
            }
        }
        .await;
        let Err(error) = handled else { return Ok(()) };
        let what = if media {
            "Error handling media message"
        } else {
            "Error handling message"
        };
        log(
            Level::Error,
            what,
            [
                ("chatId", chat_id.into()),
                ("error", error.message.as_str().into()),
            ],
        )?;
        if media {
            return self
                .reply(
                    ctx,
                    "An error occurred while processing your media. Please try again.",
                    None,
                )
                .await;
        }
        let shown = JsString::from(error.message.as_str());
        let text = classify_error_message(Thrown::Error(&shown))
            .map_err(|e| AppError::new(e.message.to_string()))?;
        self.reply_text(ctx, &text, None).await
    }

    async fn route_message(&self, ctx: Ctx) -> Result<(), AppError> {
        if self.0.state.borrow().handler.is_none() {
            return self
                .reply(
                    &ctx,
                    "Brain is not ready yet. Please try again later.",
                    None,
                )
                .await;
        }
        let user_id = ctx.sender_id_text();
        if !self.within_rate(&ctx, &user_id).await? {
            return Ok(());
        }
        let message = ctx.message();
        let text = present(message.and_then(|m| m.get("text")))
            .map(|v| {
                v.as_str()
                    .cloned()
                    .unwrap_or_else(|| text_of(v).as_str().into())
            })
            .unwrap_or_default();
        let incoming = IncomingMessage {
            channel_type: ChannelType::Telegram,
            chat_id: ctx.chat_id_text(),
            conversation_id: None,
            monitor_scope: None,
            user_id,
            text: limit_incoming_text(&text),
            attachments: None,
            reply_to: message
                .and_then(|m| m.get("reply_to_message"))
                .and_then(|r| r.get("message_id"))
                .and_then(truthy_text),
            reply_token: None,
            timestamp: ctx.timestamp(),
        };
        self.deliver(&ctx, incoming, false).await
    }
}
