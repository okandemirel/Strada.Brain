//! Confirmation prompts (an embed with buttons) and the clicks that answer them.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::ConfirmationRequest;
use sb_contracts::channels::confirmation_payload::{
    CONFIRMATION_NOT_ANSWERED, confirmation_option_at, decode_confirmation_choice,
    encode_confirmation_choice, fit_text, short_confirmation_id,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::Level;
use sb_rt::{Task, TimerHandle, set_timeout, start, yield_now};

use super::client::{DiscordInteraction, Outgoing};
use super::outbound::{Kind, invalid_channel};
use super::{DiscordChannel, log};

/// Discord's limits on a prompt.
const BUTTON_LABEL_MAX: f64 = 80.0;
const BUTTONS_PER_ROW: usize = 5;
const MAX_ACTION_ROWS: usize = 5;
const EMBED_DESCRIPTION_MAX: f64 = 4096.0;
const EMBED_FIELD_MAX: f64 = 1024.0;
/// How long a prompt waits.
const CONFIRMATION_TIMEOUT_MS: f64 = 120_000.0;

/// A prompt that is waiting for a click.
pub(super) struct Pending {
    answer: Task<JsString>,
    timeout: TimerHandle,
    chat_id: String,
    user_id: Option<String>,
    /// A button carries only an index into these.
    options: Rc<Vec<JsString>>,
}

impl Pending {
    /// `clearTimeout` and `resolve(value)`.
    pub fn settle(&self, value: JsString) {
        self.timeout.clear();
        self.answer.settle(value);
    }
}

fn object<const N: usize>(members: [(&str, Value); N]) -> Value {
    Value::Object(members.into_iter().collect::<Object>())
}

fn text(value: &JsString) -> Value {
    Value::String(value.clone())
}

/// What the builders' `validator` throws for a string of no length.
fn invalid_length() -> AppError {
    AppError::new("Invalid string length")
}

impl DiscordChannel {
    pub(super) async fn ask(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        let confirm_id = short_confirmation_id(&(self.0.random_uuid)());
        let options = Rc::new(req.options.clone());

        // The answer is a click or the timeout, apart from the send queue.
        let answer: Task<JsString> = Task::pending();
        let timeout = {
            let (this, id, answer) = (self.clone(), confirm_id.clone(), answer.clone());
            set_timeout(CONFIRMATION_TIMEOUT_MS, move || {
                this.0.state.borrow_mut().pending_confirmations.remove(&id);
                answer.settle(JsString::from(CONFIRMATION_NOT_ANSWERED));
            })
        };
        let pending = Pending {
            answer: answer.clone(),
            timeout,
            chat_id: req.chat_id.clone(),
            user_id: req.user_id.clone(),
            options,
        };
        {
            let mut state = self.0.state.borrow_mut();
            // `Map.set`: a key that is there keeps its place.
            match state.pending_confirmations.get_mut(&confirm_id) {
                Some(slot) => *slot = pending,
                None => {
                    state
                        .pending_confirmations
                        .insert(confirm_id.clone(), pending);
                }
            }
        }

        let chat_id = req.chat_id.clone();
        let kind = Kind::Confirmation {
            request: Rc::new(req),
            confirm_id: confirm_id.clone(),
        };
        // A prompt that could not be sent is not answered.
        if let Err(error) = self.enqueue(&chat_id, kind).await {
            let pending = self
                .0
                .state
                .borrow_mut()
                .pending_confirmations
                .remove(&confirm_id);
            if let Some(pending) = pending {
                pending.settle(JsString::from(CONFIRMATION_NOT_ANSWERED));
                log(
                    Level::Warn,
                    "Discord confirmation prompt could not be sent",
                    [("chatId", chat_id.into()), ("error", error.message.into())],
                )?;
            }
        }

        // A promise returned from an `async` function is looked at a tick later.
        yield_now().await;
        Ok(answer.await)
    }

    /// Sends the prompt for an already registered id. It does not wait for the answer.
    pub(super) async fn send_confirmation_prompt(
        self,
        req: Rc<ConfirmationRequest>,
        confirm_id: String,
    ) -> Result<(), AppError> {
        let channel = self.fetch(&req.chat_id).await?;
        let Some(channel) = channel.filter(|c| c.is_text_based()) else {
            return Err(invalid_channel(&req.chat_id));
        };

        // The button carries the option's index; the visible text is fitted.
        let mut buttons = Vec::new();
        for (index, option) in req.options.iter().enumerate() {
            let custom_id = encode_confirmation_choice(&confirm_id, index as f64);
            let label = fit_text(option, BUTTON_LABEL_MAX);
            if label.is_empty() {
                return Err(invalid_length());
            }
            buttons.push(object([
                ("type", Value::from(2.0)),
                ("custom_id", Value::from(custom_id.as_str())),
                ("label", text(&label)),
                ("style", Value::from(1.0)),
            ]));
        }
        let rows: Vec<Value> = buttons
            .chunks(BUTTONS_PER_ROW)
            .take(MAX_ACTION_ROWS)
            .map(|row| {
                object([
                    ("type", Value::from(1.0)),
                    ("components", Value::Array(row.to_vec())),
                ])
            })
            .collect();

        let description = fit_text(&req.question, EMBED_DESCRIPTION_MAX);
        if description.is_empty() {
            return Err(AppError::new("Received one or more errors"));
        }
        let mut embed: Object = [
            ("title", Value::from("Confirmation Required")),
            ("description", text(&description)),
            ("color", Value::from(f64::from(0xffa500))),
        ]
        .into_iter()
        .collect();
        // discord.js refuses a list as a field's value.
        if matches!(req.details, Some(Value::Array(_))) {
            return Err(AppError::new("Received one or more errors"));
        }
        let details = req.details.as_ref().and_then(Value::as_str);
        if let Some(details) = details.filter(|d| !d.is_empty()) {
            let field = object([
                ("name", Value::from("Details")),
                ("value", text(&fit_text(details, EMBED_FIELD_MAX))),
            ]);
            embed.insert("fields", Value::Array(vec![field]));
        }

        start(self.0.rate_limiter.acquire()).await;
        let message = object([
            ("embeds", Value::Array(vec![Value::Object(embed)])),
            ("components", Value::Array(rows)),
        ]);
        start(async move { channel.send(Outgoing::Rich(message)).await }).await?;
        Ok(())
    }

    /// A click on a button.
    pub(super) async fn handle_button_interaction(
        self,
        interaction: Rc<DiscordInteraction>,
        custom_id: String,
    ) -> Result<(), AppError> {
        if !self.is_allowed(&interaction.user_id, interaction.member_roles.as_deref())? {
            return self.respond(&interaction, ephemeral("Unauthorized")).await;
        }

        let Some(choice) = decode_confirmation_choice(&custom_id) else {
            return Ok(());
        };
        let found = {
            let state = self.0.state.borrow();
            state
                .pending_confirmations
                .get(&choice.confirm_id)
                .map(|p| (p.options.clone(), p.chat_id.clone(), p.user_id.clone()))
        };
        let Some((options, chat_id, user_id)) = found else {
            return Ok(());
        };
        let Some(selected) = confirmation_option_at(&options, choice.index) else {
            let response = ephemeral("This confirmation is no longer valid.");
            return self.respond(&interaction, response).await;
        };

        if interaction.channel_id != chat_id {
            let response = ephemeral("This confirmation belongs to a different channel.");
            return self.respond(&interaction, response).await;
        }

        if user_id
            .as_ref()
            .is_some_and(|u| !u.is_empty() && *u != interaction.user_id)
        {
            let response =
                ephemeral("Only the original requester can respond to this confirmation.");
            return self.respond(&interaction, response).await;
        }

        let pending = self
            .0
            .state
            .borrow_mut()
            .pending_confirmations
            .remove(&choice.confirm_id);
        if let Some(pending) = pending {
            pending.settle(selected.clone());
        }

        let mut content = JsString::from("Selected: **");
        content.push(selected);
        content.push_str("**");
        let response = object([
            ("content", Value::String(content)),
            ("components", Value::Array(Vec::new())),
            ("embeds", Value::Array(Vec::new())),
        ]);
        let actions = interaction.actions.clone();
        start(async move { actions.update(response).await }).await
    }

    /// `await interaction.reply(response)`.
    pub(super) async fn respond(
        &self,
        interaction: &DiscordInteraction,
        response: Value,
    ) -> Result<(), AppError> {
        let actions = interaction.actions.clone();
        start(async move { actions.reply(response).await }).await
    }
}

/// `{ content, ephemeral: true }`.
pub(super) fn ephemeral(content: &str) -> Value {
    object([
        ("content", Value::from(content)),
        ("ephemeral", Value::from(true)),
    ])
}
