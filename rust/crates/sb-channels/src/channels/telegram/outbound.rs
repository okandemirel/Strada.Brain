//! Outbound: one chat's sends in order, flood control, Markdown with a plain fallback, and the
//! streamed answer.

use std::future::Future;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::SendMarkdownOptions;
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::number::{number_to_string, parse_int, to_number};
use sb_log::Level;
use sb_rt::{Task, sleep, start, yield_now};

use super::channel::{Tail, TelegramChannel, log};
use super::client::ApiError;
use super::polling::object;
use crate::channels::chunk_text::chunk_text;

/// Telegram refuses bodies over 4096 characters; the rest is headroom for entities.
pub const TELEGRAM_MAX_CHARS: usize = 4000;

pub(super) fn chunks(text: &JsString) -> Vec<JsString> {
    // The limit is a positive constant.
    chunk_text(text, TELEGRAM_MAX_CHARS as f64).unwrap_or_default()
}

/// `parseInt(chatId, 10)`, `NaN` included.
pub(super) fn chat_number(chat_id: &str) -> Value {
    Value::Number(parse_int(chat_id, 10))
}

pub(super) fn string(text: &JsString) -> Value {
    Value::String(text.clone())
}

/// `parse_mode` of the Markdown sends.
const MARKDOWN: &str = "Markdown";

/// Chains `op` behind the chat's earlier sends; it starts a tick after the last one settles,
/// whether that one failed or not.
pub(super) fn enqueue_send<F>(
    channel: &TelegramChannel,
    chat_id: &str,
    op: impl FnOnce() -> F + 'static,
) -> Task<Result<(), AppError>>
where
    F: Future<Output = Result<(), AppError>> + 'static,
{
    let (previous, id) = {
        let mut state = channel.0.state.borrow_mut();
        state.last_tail += 1;
        let previous = state.send_chains.get(chat_id).map(|t| t.settled.clone());
        (previous, state.last_tail)
    };
    let result = start(async move {
        match previous {
            Some(previous) => previous.await,
            None => yield_now().await,
        }
        start(op()).await
    });
    let settled = {
        let result = result.clone();
        start(async move {
            // Swallowed, so that the next link always runs.
            let _ = result.await;
        })
    };
    let tail = Tail {
        id,
        settled: settled.clone(),
    };
    channel
        .0
        .state
        .borrow_mut()
        .send_chains
        .insert(chat_id.to_owned(), tail);
    let (channel, chat_id) = (channel.clone(), chat_id.to_owned());
    let _ = start(async move {
        settled.await;
        let mut state = channel.0.state.borrow_mut();
        if state.send_chains.get(&chat_id).is_some_and(|t| t.id == id) {
            state.send_chains.remove(&chat_id);
        }
    });
    result
}

impl TelegramChannel {
    /// One chunk, tried again while Telegram throttles. Returns the sent message's id.
    pub(super) async fn send_chunk_with_retry(
        &self,
        id: Value,
        chunk: &JsString,
        parse_mode: Option<&str>,
    ) -> Result<Option<f64>, ApiError> {
        const MAX_ATTEMPTS: f64 = 4.0;
        let mut attempt = 1.0;
        loop {
            let mut payload = object([("chat_id", id.clone()), ("text", string(chunk))]);
            if let Some(mode) = parse_mode {
                payload.insert("parse_mode", Value::from(mode));
            }
            match self.api().call("sendMessage", payload, None).await {
                Ok(sent) => {
                    return Ok(sent.get("message_id").and_then(Value::as_number));
                }
                Err(ApiError::Telegram {
                    error_code,
                    retry_after,
                    ..
                }) if error_code == 429.0 && attempt < MAX_ATTEMPTS => {
                    let seconds = retry_after.map_or(Value::Number(attempt), |v| *v);
                    let delay = match &seconds {
                        Value::Number(n) => *n,
                        Value::String(s) => to_number(&s.to_string_lossy()),
                        _ => f64::NAN,
                    };
                    log(
                        Level::Warn,
                        "Telegram flood control; retrying after delay",
                        [
                            ("chatId", chat_id_text(&id).into()),
                            ("retryAfter", seconds.into()),
                            ("attempt", attempt.into()),
                        ],
                    )
                    .map_err(|e| ApiError::Other(Box::new(e)))?;
                    sleep(delay * 1000.0).await;
                    attempt += 1.0;
                }
                Err(error) => return Err(error),
            }
        }
    }

    pub(super) async fn send_plain(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        let id = chat_number(chat_id);
        let (this, text) = (self.clone(), text.clone());
        let sent = enqueue_send(self, chat_id, move || async move {
            for chunk in chunks(&text) {
                this.send_chunk_with_retry(id.clone(), &chunk, None).await?;
            }
            Ok(())
        })
        .await;
        // The promise an `async` function returns is adopted one tick later.
        yield_now().await;
        sent
    }

    pub(super) async fn send_formatted(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        let id = chat_number(chat_id);
        let attribution = options.and_then(|o| o.response_attribution);
        let (this, markdown, chat) = (self.clone(), markdown.clone(), chat_id.to_owned());
        let sent = enqueue_send(self, chat_id, move || async move {
            // Chunked before sending, so that the plain fallback is bounded too.
            for chunk in chunks(&markdown) {
                let message_id = start({
                    let (this, id, chat) = (this.clone(), id.clone(), chat.clone());
                    async move { this.send_markdown_chunk(id, &chat, &chunk).await }
                })
                .await?;
                // A final response is recorded under every message it was sent as.
                if let (Some(attribution), Some(message_id)) = (&attribution, message_id) {
                    let port = this.0.state.borrow().feedback_port.clone();
                    if let Some(port) = port {
                        port.record_response(
                            &chat,
                            &number_to_string(message_id),
                            attribution.clone(),
                        );
                    }
                }
            }
            Ok(())
        })
        .await;
        yield_now().await;
        sent
    }

    /// One bounded chunk as Markdown, else as plain text.
    async fn send_markdown_chunk(
        &self,
        id: Value,
        chat_id: &str,
        chunk: &JsString,
    ) -> Result<Option<f64>, AppError> {
        match self
            .send_chunk_with_retry(id.clone(), chunk, Some(MARKDOWN))
            .await
        {
            Ok(message_id) => Ok(message_id),
            Err(error) => {
                log(
                    Level::Warn,
                    "Telegram markdown send failed; retrying chunk as plain text",
                    [
                        ("chatId", chat_id.into()),
                        ("error", AppError::from(error).message.into()),
                    ],
                )?;
                Ok(self.send_chunk_with_retry(id, chunk, None).await?)
            }
        }
    }

    pub(super) async fn send_typing(&self, chat_id: &str) -> Result<(), AppError> {
        let payload = object([
            ("chat_id", chat_number(chat_id)),
            ("action", Value::from("typing")),
        ]);
        self.api().call("sendChatAction", payload, None).await?;
        Ok(())
    }

    /// A placeholder message, whose id the later edits name.
    pub(super) async fn stream_placeholder(&self, chat_id: &str) -> Option<String> {
        let payload = object([
            ("chat_id", chat_number(chat_id)),
            ("text", Value::from("...")),
        ]);
        let sent = self.api().call("sendMessage", payload, None).await.ok()?;
        match sent.get("message_id") {
            Some(Value::Number(n)) => Some(number_to_string(*n)),
            Some(Value::String(s)) => Some(s.to_string_lossy()),
            _ => Some("undefined".to_owned()),
        }
    }

    async fn edit(
        &self,
        id: Value,
        message_id: Value,
        text: &JsString,
        parse_mode: Option<&str>,
    ) -> Result<(), ApiError> {
        let mut payload = object([
            ("chat_id", id),
            ("message_id", message_id),
            ("text", string(text)),
        ]);
        if let Some(mode) = parse_mode {
            payload.insert("parse_mode", Value::from(mode));
        }
        self.api().call("editMessageText", payload, None).await?;
        Ok(())
    }

    /// The latest part of the answer so far, within the limit.
    pub(super) async fn preview(&self, chat_id: &str, stream_id: &str, accumulated: &JsString) {
        let text = if accumulated.len() > TELEGRAM_MAX_CHARS {
            let mut text = JsString::from("…");
            text.push(&accumulated.slice(-(TELEGRAM_MAX_CHARS as i64 - 1), None));
            text
        } else if accumulated.is_empty() {
            JsString::from("...")
        } else {
            accumulated.clone()
        };
        let message_id = Value::Number(parse_int(stream_id, 10));
        // An edit fails when the text has not changed.
        let _ = self
            .edit(chat_number(chat_id), message_id, &text, None)
            .await;
    }

    /// The placeholder takes the first chunk; the rest follow as new messages.
    pub(super) async fn finalize(
        &self,
        chat_id: &str,
        stream_id: &str,
        final_text: &JsString,
    ) -> Result<(), AppError> {
        let id = chat_number(chat_id);
        let message_id = Value::Number(parse_int(stream_id, 10));
        let chunks = chunks(final_text);
        if chunks.is_empty() {
            return Ok(());
        }
        let (this, chat) = (self.clone(), chat_id.to_owned());
        enqueue_send(self, chat_id, move || async move {
            let edited = start({
                let (this, id) = (this.clone(), id.clone());
                let first = chunks.first().cloned().unwrap_or_default();
                async move { this.edit_placeholder(id, message_id, &first).await }
            })
            .await;
            // Without a usable placeholder the whole answer is sent.
            let skip = usize::from(edited);
            for chunk in chunks.into_iter().skip(skip) {
                let (this, id, chat) = (this.clone(), id.clone(), chat.clone());
                start(async move { this.send_markdown_chunk(id, &chat, &chunk).await }).await?;
            }
            Ok(())
        })
        .await
    }

    /// Edits the placeholder, as Markdown and then plain. False when neither took.
    async fn edit_placeholder(&self, id: Value, message_id: Value, text: &JsString) -> bool {
        for mode in [Some(MARKDOWN), None] {
            match self.edit(id.clone(), message_id.clone(), text, mode).await {
                Ok(()) => return true,
                // The placeholder already shows exactly this text.
                Err(error) => {
                    if error.to_string().contains("message is not modified") {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// `String(id)` of a chat number.
fn chat_id_text(id: &Value) -> String {
    number_to_string(id.as_number().unwrap_or(f64::NAN))
}
