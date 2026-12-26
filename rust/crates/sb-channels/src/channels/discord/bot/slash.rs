//! Interactions: the slash commands, their deferred replies and their registration.

use std::future::IntoFuture as _;
use std::rc::Rc;

use sb_contracts::channels::channel_messages_interface::{
    ChannelType, IncomingMessage, limit_incoming_text,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_log::Level;
use sb_rt::{date_now, process_uptime, start, yield_now};

use super::client::{CommandOption, DiscordInteraction, InteractionKind};
use super::confirmations::ephemeral;
use super::inbound::classify;
use super::{DiscordChannel, log};

/// Answers a slash command whose reply was not produced while it was handled.
const COMMAND_ACCEPTED_REPLY: &str = "Request received — the reply is posted in this channel.";

/// `interaction.editReply` for a command that waits for its reply.
pub(super) type ReplyCallback = Rc<dyn Fn(JsString) -> LocalFuture<'static, Result<(), AppError>>>;

/// `ApplicationCommandOptionType`.
const STRING: f64 = 3.0;
const INTEGER: f64 = 4.0;

/// `interaction.options.getString` and `getInteger`: the value of an option of `kind`.
fn option<'a>(
    options: &'a [CommandOption],
    name: &str,
    kind: f64,
    required: bool,
) -> Result<Option<&'a Value>, AppError> {
    let Some(found) = options.iter().find(|o| o.name == name) else {
        if required {
            return Err(AppError::new(format!(
                "Required option \"{name}\" not found."
            )));
        }
        return Ok(None);
    };
    if found.kind != kind {
        return Err(AppError::new(format!(
            "Option \"{name}\" is of type: {}; expected {}.",
            number_to_string(found.kind),
            number_to_string(kind)
        )));
    }
    let empty = matches!(found.value, Value::Undefined | Value::Null);
    if required && empty {
        return Err(AppError::new(format!(
            "Required option \"{name}\" is of type: {}; expected a non-empty value.",
            number_to_string(found.kind)
        )));
    }
    Ok((!empty).then_some(&found.value))
}

/// The value as a template writes it.
fn written(value: &Value) -> JsString {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(n) => JsString::from(number_to_string(*n).as_str()),
        Value::Bool(b) => JsString::from(if *b { "true" } else { "false" }),
        _ => JsString::new(),
    }
}

fn get_string(
    options: &[CommandOption],
    name: &str,
    required: bool,
) -> Result<Option<JsString>, AppError> {
    Ok(option(options, name, STRING, required)?.map(written))
}

/// A template literal.
fn join(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn field(name: &str, value: &str, inline: bool) -> Value {
    let mut members: Object = [("name", Value::from(name)), ("value", Value::from(value))]
        .into_iter()
        .collect();
    if inline {
        members.insert("inline", Value::from(true));
    }
    Value::Object(members)
}

fn embeds(embed: Object) -> Value {
    let list = Value::Array(vec![Value::Object(embed)]);
    Value::Object([("embeds", list)].into_iter().collect())
}

impl DiscordChannel {
    pub(super) async fn on_interaction(self, interaction: Rc<DiscordInteraction>) {
        let handled = match &interaction.kind {
            InteractionKind::Button { custom_id } => {
                let custom_id = custom_id.clone();
                start(
                    self.clone()
                        .handle_button_interaction(interaction.clone(), custom_id),
                )
                .await
            }
            InteractionKind::ChatInput { .. } => {
                start(self.clone().handle_slash_command(interaction.clone())).await
            }
            InteractionKind::Other => Ok(()),
        };
        if let Err(error) = handled {
            let _ = log(
                Level::Error,
                "Error handling interaction",
                [("error", error.message.into())],
            );
        }
    }

    async fn handle_slash_command(
        self,
        interaction: Rc<DiscordInteraction>,
    ) -> Result<(), AppError> {
        if !self.is_allowed(&interaction.user_id, interaction.member_roles.as_deref())? {
            let response = ephemeral("You are not authorized to use Strada Brain.");
            return self.respond(&interaction, response).await;
        }
        let InteractionKind::ChatInput {
            command_name,
            options,
        } = &interaction.kind
        else {
            return Ok(());
        };

        let text = match command_name.as_str() {
            "ask" => {
                let raw = option(options, "question", STRING, true)?;
                self.defer(&interaction).await?;
                match raw {
                    Some(value @ Value::String(_)) => written(value),
                    // `limitIncomingText` cuts what only a string can be cut as.
                    _ => return Err(AppError::new("text.slice is not a function")),
                }
            }
            "analyze" => {
                self.defer(&interaction).await?;
                JsString::from("Analyze project structure")
            }
            "generate" => {
                let kind = get_string(options, "type", true)?.unwrap_or_default();
                let name = get_string(options, "name", true)?.unwrap_or_default();
                let description = get_string(options, "description", false)?.unwrap_or_default();
                self.defer(&interaction).await?;
                let mut text = join(&[
                    &units("Create "),
                    kind.units(),
                    &units(" named \""),
                    name.units(),
                    &units("\""),
                ]);
                if !description.is_empty() {
                    text.push_str(": ");
                    text.push(&description);
                }
                text
            }
            "status" => return self.status(&interaction).await,
            "help" => return self.help(&interaction).await,
            "autonomous" => {
                let action = get_string(options, "action", true)?.unwrap_or_default();
                let hours = option(options, "hours", INTEGER, false)?;
                self.defer(&interaction).await?;
                let mut text = join(&[&units("/autonomous "), action.units()]);
                // `hours ? …`: 0 and NaN are left out.
                if let Some(hours) = hours.filter(|h| truthy(h)) {
                    text.push_str(" ");
                    text.push(&written(hours));
                }
                text
            }
            "model" => {
                let action = get_string(options, "action", true)?.unwrap_or_default();
                let model = get_string(options, "model", false)?;
                self.defer(&interaction).await?;
                let mut text = join(&[&units("/model "), action.units()]);
                if let Some(model) = model.filter(|m| !m.is_empty()) {
                    text.push_str(" ");
                    text.push(&model);
                }
                text
            }
            "search" => {
                let query = get_string(options, "query", true)?.unwrap_or_default();
                let kind =
                    get_string(options, "type", false)?.unwrap_or_else(|| JsString::from("all"));
                self.defer(&interaction).await?;
                join(&[&units("Search "), kind.units(), &units(": "), query.units()])
            }
            "thread" => return self.thread(&interaction, options).await,
            _ => {
                return self
                    .respond(&interaction, ephemeral("Unknown command"))
                    .await;
            }
        };

        let message = IncomingMessage {
            channel_type: ChannelType::Discord,
            chat_id: interaction.channel_id.clone(),
            conversation_id: None,
            monitor_scope: None,
            user_id: interaction.user_id.clone(),
            text: limit_incoming_text(&text),
            attachments: None,
            reply_to: None,
            // Each command gets a reply slot of its own.
            reply_token: Some(interaction.id.clone()),
            timestamp: date_now(),
        };
        let actions = interaction.actions.clone();
        let callback: ReplyCallback = Rc::new(move |response| {
            let actions = actions.clone();
            // The callback is an `async` function of its own, whose promise is awaited in turn.
            let answered =
                async move { start(async move { actions.edit_reply(response).await }).await };
            Box::pin(start(answered).into_future())
        });
        start(self.clone().route_message(message, callback)).await
    }

    async fn defer(&self, interaction: &DiscordInteraction) -> Result<(), AppError> {
        let actions = interaction.actions.clone();
        start(async move { actions.defer_reply().await }).await
    }

    async fn edit(
        &self,
        interaction: &DiscordInteraction,
        content: JsString,
    ) -> Result<(), AppError> {
        let actions = interaction.actions.clone();
        start(async move { actions.edit_reply(content).await }).await
    }

    async fn status(&self, interaction: &DiscordInteraction) -> Result<(), AppError> {
        let tag = self.0.client.user().and_then(|u| u.tag);
        let latency = format!("{}ms", number_to_string(self.0.client.ping()));
        let uptime = format!("{}m", number_to_string((process_uptime() / 60.0).floor()));
        let queued = number_to_string(self.0.queue.size() as f64);
        let fields = vec![
            field("Bot", tag.as_deref().unwrap_or("Unknown"), true),
            field("Latency", &latency, true),
            field("Uptime", &uptime, true),
            field("Queue Size", &queued, true),
        ];
        // `new Date().toISOString()` of the clock, which is always in range.
        let timestamp = sb_js::date::to_iso_string(date_now()).unwrap_or_default();
        let embed: Object = [
            ("title", Value::from("Strada Brain Status")),
            ("description", Value::from("System is operational")),
            ("color", Value::from(f64::from(0x00ff00))),
            ("fields", Value::Array(fields)),
            ("timestamp", Value::from(timestamp.as_str())),
        ]
        .into_iter()
        .collect();
        self.respond(interaction, embeds(embed)).await
    }

    async fn help(&self, interaction: &DiscordInteraction) -> Result<(), AppError> {
        let fields = [
            (
                "/ask <question>",
                "Ask Strada Brain a question about your project",
            ),
            (
                "/analyze",
                "Analyze your Unity/Strada.Core project structure",
            ),
            (
                "/generate <type> <name> [description]",
                "Generate a module, system, component, or mediator",
            ),
            ("/status", "Show system status and health"),
            ("/help", "Show this help message"),
        ]
        .map(|(name, value)| field(name, value, false));
        let footer: Object = [(
            "text",
            Value::from("Just type naturally for conversational interactions!"),
        )]
        .into_iter()
        .collect();
        let embed: Object = [
            ("title", Value::from("Strada Brain Help")),
            (
                "description",
                Value::from("Your AI-powered Unity development assistant"),
            ),
            ("color", Value::from(f64::from(0x0099ff))),
            ("fields", Value::Array(fields.to_vec())),
            ("footer", Value::Object(footer)),
        ]
        .into_iter()
        .collect();
        self.respond(interaction, embeds(embed)).await
    }

    async fn thread(
        &self,
        interaction: &DiscordInteraction,
        options: &[CommandOption],
    ) -> Result<(), AppError> {
        let topic = get_string(options, "topic", true)?.unwrap_or_default();
        let initial = get_string(options, "initial_message", false)?;
        self.defer(interaction).await?;

        let made = async {
            let (this, channel_id) = (self.clone(), interaction.channel_id.clone());
            let thread_id =
                start(async move { this.create_thread(&channel_id, &topic, None).await }).await?;
            if let Some(initial) = initial.filter(|m| !m.is_empty()) {
                let (this, id) = (self.clone(), thread_id.clone());
                start(async move { this.send_in_thread(&id, &initial, false).await }).await?;
            }
            let content = format!("Created thread: <#{thread_id}>");
            self.edit(interaction, JsString::from(content.as_str()))
                .await
        }
        .await;
        if let Err(error) = made {
            log(
                Level::Error,
                "Failed to create thread from slash command",
                [("error", error.message.into())],
            )?;
            let content = "Could not create a thread in this channel.";
            self.edit(interaction, JsString::from(content)).await?;
        }
        Ok(())
    }

    async fn route_message(
        self,
        message: IncomingMessage,
        callback: ReplyCallback,
    ) -> Result<(), AppError> {
        let Some(handler) = self.0.state.borrow().handler.clone() else {
            let text = JsString::from("Brain is not ready yet. Please try again later.");
            return callback(text).await;
        };

        let chat_id = message.chat_id.clone();
        let key = message
            .reply_token
            .clone()
            .unwrap_or_else(|| chat_id.clone());
        // So that a send to this channel goes to the interaction.
        self.register_reply_callback(&chat_id, &key, callback.clone());

        // A callback still pending when the handler returns answers the interaction now: it is
        // not kept, as it would capture whatever reached the channel next.
        if let Err(error) = start(handler(message)).await {
            if self.remove_reply_callback(&chat_id, &key) {
                let text = classify(&error)?;
                // A failure to answer is dropped; the `catch` takes a tick either way.
                let _ = callback(text).await;
                yield_now().await;
            }
            return Err(error);
        }
        if self.remove_reply_callback(&chat_id, &key) {
            callback(JsString::from(COMMAND_ACCEPTED_REPLY)).await?;
        }
        Ok(())
    }

    fn register_reply_callback(&self, chat_id: &str, key: &str, callback: ReplyCallback) {
        let mut state = self.0.state.borrow_mut();
        state.reply_callbacks.insert(key.to_owned(), callback);
        state
            .reply_tokens
            .entry(chat_id.to_owned())
            .or_default()
            .push(key.to_owned());
    }

    /// Takes the oldest reply waiting for a channel.
    pub(super) fn take_reply_callback(&self, chat_id: &str) -> Option<ReplyCallback> {
        let mut state = self.0.state.borrow_mut();
        let tokens = state.reply_tokens.get_mut(chat_id)?;
        if tokens.is_empty() {
            return None;
        }
        let key = tokens.remove(0);
        if tokens.is_empty() {
            state.reply_tokens.remove(chat_id);
        }
        state.reply_callbacks.remove(&key)
    }

    /// Removes a still waiting reply, and says whether it was waiting.
    fn remove_reply_callback(&self, chat_id: &str, key: &str) -> bool {
        let mut state = self.0.state.borrow_mut();
        if state.reply_callbacks.remove(key).is_none() {
            return false;
        }
        let Some(tokens) = state.reply_tokens.get_mut(chat_id) else {
            return true;
        };
        if let Some(at) = tokens.iter().position(|t| t == key) {
            tokens.remove(at);
        }
        if tokens.is_empty() {
            state.reply_tokens.remove(chat_id);
        }
        true
    }

    pub(super) async fn register_slash_commands(self) -> Result<(), AppError> {
        let app_id = self
            .0
            .client
            .user()
            .map(|u| u.id)
            .filter(|id| !id.is_empty());
        let Some(app_id) = app_id else {
            return log(
                Level::Warn,
                "Cannot register slash commands: client user ID not available yet",
                [],
            );
        };
        log(Level::Info, "Registering Discord slash commands...", [])?;

        let registered = async {
            // `await import("discord.js")`: a module that is already loaded comes seven ticks
            // later.
            for _ in 0..7 {
                yield_now().await;
            }
            let commands: Vec<Value> = self
                .0
                .options
                .slash_commands
                .iter()
                .map(|c| c.data.clone())
                .collect();
            let count = commands.len();
            let guild_id = self.0.options.guild_id.clone().filter(|g| !g.is_empty());
            let scope = if guild_id.is_some() {
                "guild"
            } else {
                "global"
            };
            let this = self.clone();
            start(async move {
                this.0
                    .client
                    .put_commands(
                        &this.0.token,
                        &app_id,
                        guild_id.as_deref(),
                        Value::Array(commands),
                    )
                    .await
            })
            .await?;
            log(
                Level::Info,
                format!("Registered {count} {scope} slash commands"),
                [],
            )
        }
        .await;
        match registered {
            Ok(()) => Ok(()),
            Err(error) => log(
                Level::Error,
                "Failed to register slash commands",
                [("error", error.message.into())],
            ),
        }
    }
}

/// JavaScript truthiness of an option's value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}
