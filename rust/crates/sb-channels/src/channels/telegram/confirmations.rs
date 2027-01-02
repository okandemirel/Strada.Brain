//! Confirmation prompts with an inline keyboard, and the clicks that answer them.

use std::cell::RefCell;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::ConfirmationRequest;
use sb_contracts::channels::confirmation_payload::{
    CONFIRMATION_NOT_ANSWERED, confirmation_option_at, decode_confirmation_choice,
    encode_confirmation_choice, short_confirmation_id,
};
use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, JsString, template_string};
use sb_log::Level;
use sb_rt::{Task, TimerHandle, set_timeout};

use super::channel::{TelegramChannel, log};
use super::inbound::Ctx;
use super::outbound::{chat_number, chunks, string};
use super::polling::object;

/// How long a prompt waits.
const CONFIRMATION_TIMEOUT_MS: f64 = 120_000.0;

/// A prompt that is waiting for a click.
pub(super) struct Pending {
    answer: Task<JsString>,
    timeout: RefCell<Option<TimerHandle>>,
    pub chat_id: String,
    pub user_id: Option<String>,
    /// A button carries only an index into these.
    pub options: Vec<JsString>,
}

impl Pending {
    /// `clearTimeout` and `resolve(value)`.
    pub fn settle(&self, value: JsString) {
        if let Some(timeout) = self.timeout.take() {
            timeout.clear();
        }
        self.answer.settle(value);
    }
}

impl TelegramChannel {
    pub(super) async fn ask(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        let chat = chat_number(&req.chat_id);
        let confirm_id = short_confirmation_id(&(self.0.random_uuid)());
        let options = req.options;

        // The button carries the option's index: `callback_data` is at most 64 bytes.
        let buttons = options
            .iter()
            .enumerate()
            .map(|(index, option)| {
                Value::Object(object([
                    ("text", string(option)),
                    (
                        "callback_data",
                        Value::from(encode_confirmation_choice(&confirm_id, index as f64).as_str()),
                    ),
                ]))
            })
            .collect();
        let mut keyboard = Object::new();
        keyboard.insert("inline_keyboard", Value::Array(vec![Value::Array(buttons)]));

        let mut message = req.question;
        match &req.details {
            Some(Value::String(details)) if !details.is_empty() => {
                message.push_str("\n\n");
                message.push(details);
            }
            // A list is truthy even when empty, and stands joined in the template.
            Some(list @ Value::Array(_)) => {
                let mut depth = DepthGuard::new(1000);
                let joined =
                    template_string(list, &mut depth).map_err(|e| AppError::new(e.message))?;
                message.push_str("\n\n");
                message.push_str(&joined);
            }
            _ => {}
        }

        // A long question is sent in chunks, the keyboard on the last.
        let chunks = chunks(&message);
        for (i, chunk) in chunks.iter().enumerate() {
            let mut payload = object([("chat_id", chat.clone()), ("text", string(chunk))]);
            if i + 1 == chunks.len() {
                payload.insert("reply_markup", Value::Object(keyboard.clone()));
            }
            if let Err(error) = self.api().call("sendMessage", payload, None).await {
                // Nobody saw the prompt.
                log(
                    Level::Warn,
                    "Telegram confirmation prompt could not be sent",
                    [
                        ("chatId", req.chat_id.as_str().into()),
                        ("error", AppError::from(error).message.into()),
                    ],
                )?;
                return Ok(JsString::from(CONFIRMATION_NOT_ANSWERED));
            }
        }

        let answer: Task<JsString> = Task::pending();
        let (this, id, late) = (self.clone(), confirm_id.clone(), answer.clone());
        let timeout = set_timeout(CONFIRMATION_TIMEOUT_MS, move || {
            this.0.state.borrow_mut().pending.remove(&id);
            late.settle(JsString::from(CONFIRMATION_NOT_ANSWERED));
        });
        let pending = Pending {
            answer: answer.clone(),
            timeout: RefCell::new(Some(timeout)),
            chat_id: req.chat_id,
            user_id: req.user_id,
            options,
        };
        {
            let mut state = self.0.state.borrow_mut();
            // A `Map` keeps a key where it first stood.
            match state.pending.get_mut(&confirm_id) {
                Some(standing) => *standing = pending,
                None => {
                    state.pending.insert(confirm_id, pending);
                }
            }
        }
        // The promise made here is the one the `async` function returns.
        Ok(answer.await)
    }

    /// The `callback_query:data` handler without the middleware before it, which the original's
    /// tests call by itself.
    #[cfg(any(test, feature = "test-hooks"))]
    pub async fn handle_callback_query(&self, update: std::rc::Rc<Value>) {
        let ctx = Ctx {
            update,
            matched: None,
        };
        self.answer_click(ctx).await;
    }

    /// `callback_query:data`. What it throws is logged here.
    pub(super) async fn answer_click(&self, ctx: Ctx) {
        if let Err(error) = self.click(&ctx).await {
            let _ = log(
                Level::Error,
                "Telegram callback query handler error",
                [("error", error.message.into())],
            );
        }
    }

    async fn click(&self, ctx: &Ctx) -> Result<(), AppError> {
        let user_id = ctx.sender_id();
        let allowed = match user_id {
            Some(id) if id != 0.0 => self.allowed(id)?,
            _ => false,
        };
        if !allowed {
            return self.answer_callback(ctx, "Unauthorized").await;
        }

        let data = match ctx.update.get("callback_query").and_then(|q| q.get("data")) {
            Some(Value::String(data)) => data.to_string_lossy(),
            _ => return Ok(()),
        };
        let Some(choice) = decode_confirmation_choice(&data) else {
            return Ok(());
        };

        let chosen = {
            let mut state = self.0.state.borrow_mut();
            match state.pending.get(&choice.confirm_id) {
                // Timed out, already answered, or asked before a restart.
                None => Err("This confirmation is no longer pending."),
                Some(pending) => {
                    match confirmation_option_at(&pending.options, choice.index).cloned() {
                        None => Err("Confirmation is no longer valid."),
                        Some(_) if ctx.chat_id_text() != pending.chat_id => {
                            Err("Confirmation is no longer valid.")
                        }
                        Some(_)
                            if pending.user_id.as_deref().is_some_and(|owner| {
                                !owner.is_empty() && owner != ctx.sender_id_text()
                            }) =>
                        {
                            Err("Only the original requester can respond.")
                        }
                        Some(option) => Ok((option, state.pending.remove(&choice.confirm_id))),
                    }
                }
            }
        };
        match chosen {
            Err(refusal) => self.answer_callback(ctx, refusal).await,
            Ok((option, pending)) => {
                if let Some(pending) = pending {
                    pending.settle(option.clone());
                }
                let mut text = JsString::from("Selected: ");
                text.push(&option);
                self.answer_callback_text(ctx, &text).await
            }
        }
    }

    async fn answer_callback(&self, ctx: &Ctx, text: &str) -> Result<(), AppError> {
        self.answer_callback_text(ctx, &JsString::from(text)).await
    }

    async fn answer_callback_text(&self, ctx: &Ctx, text: &JsString) -> Result<(), AppError> {
        let Some(id) = ctx.update.get("callback_query").and_then(|q| q.get("id")) else {
            return Err(AppError::new(
                "Missing information for API call to answerCallbackQuery",
            ));
        };
        let payload = object([("callback_query_id", id.clone()), ("text", string(text))]);
        self.api()
            .call("answerCallbackQuery", payload, None)
            .await?;
        Ok(())
    }
}
