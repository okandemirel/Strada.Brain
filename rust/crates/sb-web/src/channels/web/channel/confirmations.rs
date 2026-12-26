//! Questions put to the user and the answers that came back.

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{ConfirmationRequest, IChannelInteractive};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::{Task, date_now, set_timeout};

use super::super::node_bytes::random_uuid;
use super::{
    CONFIRMATION_TTL_MS, PendingConfirmation, SettledConfirmation, WebChannel, log_debug, map_set,
    object,
};

const MAX_SETTLED_CONFIRMATIONS: usize = 100;

/// A `confirmation_ack` frame.
pub(super) fn confirmation_ack(confirm_id: Value, status: &str) -> Value {
    object([
        ("type", "confirmation_ack".into()),
        ("confirmId", confirm_id),
        ("status", status.into()),
    ])
}

impl WebChannel {
    /// Keeps an answered confirmation so that a re-sent reply is acked again.
    pub(super) fn record_settled_confirmation(
        &self,
        confirm_id: &str,
        chat_id: &str,
        option: JsString,
    ) {
        let now = date_now();
        let mut settled = self.0.settled_confirmations.borrow_mut();
        settled.retain(|_, entry| entry.expires_at > now);
        while settled.len() >= MAX_SETTLED_CONFIRMATIONS {
            if settled.pop_front().is_none() {
                break;
            }
        }
        map_set(
            &mut settled,
            confirm_id,
            SettledConfirmation {
                chat_id: chat_id.to_owned(),
                option,
                expires_at: now + CONFIRMATION_TTL_MS,
            },
        );
    }

    /// The chat and the option of an answered confirmation that has not expired.
    pub(super) fn get_settled_confirmation(&self, confirm_id: &str) -> Option<(String, JsString)> {
        let mut settled = self.0.settled_confirmations.borrow_mut();
        let entry = settled.get(confirm_id)?;
        if entry.expires_at <= date_now() {
            settled.remove(confirm_id);
            return None;
        }
        Some((entry.chat_id.clone(), entry.option.clone()))
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for WebChannel {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        let confirm_id = random_uuid();
        let mut frame = Object::new();
        frame.insert("type", "confirmation");
        frame.insert("confirmId", confirm_id.as_str());
        frame.insert("question", req.question);
        frame.insert(
            "options",
            Value::Array(req.options.into_iter().map(Value::from).collect()),
        );
        if let Some(details) = req.details {
            frame.insert("details", details);
        }
        // Without a live socket nobody can answer: "timeout" at once.
        if !self.send_to_client(&req.chat_id, Value::Object(frame)) {
            log_debug(
                "requestConfirmation: no live client; resolving as timeout",
                &[("chatId", req.chat_id.into())],
            );
            return Ok("timeout".into());
        }

        let answer: Task<JsString> = Task::pending();
        let timer = {
            let (channel, id) = (self.clone(), confirm_id.clone());
            let (chat_id, answer) = (req.chat_id.clone(), answer.clone());
            set_timeout(CONFIRMATION_TTL_MS, move || {
                channel.0.pending_confirmations.borrow_mut().remove(&id);
                answer.settle("timeout".into());
                // Releases a dialog still waiting on its ack.
                channel.send_to_client(&chat_id, confirmation_ack(id.as_str().into(), "unknown"));
            })
        };
        map_set(
            &mut self.0.pending_confirmations.borrow_mut(),
            &confirm_id,
            PendingConfirmation {
                resolve: answer.clone(),
                timer,
                chat_id: req.chat_id,
            },
        );
        Ok(answer.await)
    }
}
