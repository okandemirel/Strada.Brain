//! `confirmation_response` and `feedback`: what the user says about something sent to them.

use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType,
};
use sb_js::JsString;
use sb_js::json::Value;

use super::super::confirmations::confirmation_ack;
use super::super::{Client, WebChannel};
use super::{Handled, string_or_empty};

impl WebChannel {
    pub(super) fn on_confirmation_response(&self, chat_id: &str, data: &Value) -> Handled {
        let confirm_id = string_or_empty(data, "confirmId")?;
        let option = string_or_empty(data, "option")?;
        // A lone surrogate is in no id this channel made.
        let key = confirm_id.to_utf8().unwrap_or_default();
        let ack = |status| {
            self.send_to_client(chat_id, confirmation_ack(confirm_id.clone().into(), status));
        };
        let pending_chat = self
            .0
            .pending_confirmations
            .borrow()
            .get(&key)
            .map(|pending| pending.chat_id.clone());
        let Some(pending_chat) = pending_chat else {
            // Only the identical reply of the chat that settled it is acked again.
            let same = self
                .get_settled_confirmation(&key)
                .is_some_and(|(chat, settled)| chat == chat_id && settled == option);
            ack(if same { "accepted" } else { "unknown" });
            return Ok(());
        };
        if !pending_chat.is_empty() && pending_chat != chat_id {
            self.send_text_frame(chat_id, "Confirmation does not belong to this session.");
            return Ok(());
        }
        let pending = self.0.pending_confirmations.borrow_mut().remove(&key);
        let Some(pending) = pending else {
            return Ok(());
        };
        pending.timer.clear();
        self.record_settled_confirmation(&key, chat_id, option.clone());
        pending.resolve.settle(option);
        // Only now may the client drop its dialog.
        ack("accepted");
        Ok(())
    }

    pub(super) fn on_feedback(
        &self,
        chat_id: &str,
        client: Option<&Client>,
        data: &Value,
    ) -> Handled {
        let feedback_type = string_or_empty(data, "feedbackType")?;
        let message_id = data
            .get("messageId")
            .and_then(Value::as_str)
            .map(|id| id.slice(0, Some(100)))
            .unwrap_or_default();
        let reaction = match feedback_type.to_utf8().as_deref() {
            Some("thumbs_up") => ReactionType::ThumbsUp,
            Some("thumbs_down") => ReactionType::ThumbsDown,
            _ => return Ok(()),
        };
        if message_id.is_empty() {
            return Ok(());
        }
        let port = self.0.feedback_port.borrow().clone();
        let Some(port) = port else { return Ok(()) };
        let user_id = client.map_or_else(
            || chat_id.to_owned(),
            |client| client.profile_id.borrow().clone(),
        );
        port.react(
            reaction,
            ReactionTarget {
                chat_id: chat_id.to_owned(),
                message_ref: Some(JsString::to_string_lossy(&message_id)),
            },
            Some(&user_id),
            ReactionSource::Button,
        );
        Ok(())
    }
}
