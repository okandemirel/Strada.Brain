//! What goes out to a chat: the answer frames, streams, and the buffer for answers that find no
//! live socket.

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    IChannelRichMessaging, IChannelSender, IChannelStreaming, SendMarkdownOptions,
};
use sb_contracts::channels::channel_messages_interface::Attachment;
use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::super::node_bytes::random_uuid;
use super::super::transport::ws::WsSocket;
use super::super::ws_protocol::{StreamUpdatePayload, next_stream_update};
use super::{WebChannel, log_debug, map_set, object, stringify};

pub(super) const MAX_PENDING_DELIVERY_FRAMES: usize = 20;
/// Frame types kept for a chat that has no live socket.
const REPLAYABLE_FRAME_TYPES: [&str; 5] = [
    "markdown",
    "text",
    "system",
    "confirmation_ack",
    "attachment",
];

/// A `{type, text, messageId}` frame.
pub(super) fn text_frame(kind: &str, text: JsString) -> Value {
    object([
        ("type", kind.into()),
        ("text", text.into()),
        ("messageId", random_uuid().into()),
    ])
}

impl WebChannel {
    /// Sends `data` to the chat's live socket. `false` when there is none.
    pub(super) fn send_to_client(&self, chat_id: &str, data: Value) -> bool {
        let client = self.0.clients.borrow().get(chat_id).cloned();
        if let Some(client) = client.as_ref().filter(|client| client.ws.is_open()) {
            self.send_json(&client.ws, &data);
            return true;
        }
        let kind = data.get("type").and_then(Value::as_str).cloned();
        if REPLAYABLE_FRAME_TYPES
            .iter()
            .any(|replayable| kind.as_ref().is_some_and(|kind| *kind == *replayable))
        {
            self.buffer_pending_delivery(chat_id, data);
        } else if client.is_none() {
            let mut entries = vec![("chatId", chat_id.into())];
            if let Some(kind) = kind {
                entries.push(("type", kind.to_string_lossy().into()));
            }
            log_debug(
                "sendToClient: no active WS client for chatId, response may be lost",
                &entries,
            );
        }
        false
    }

    fn buffer_pending_delivery(&self, chat_id: &str, data: Value) {
        let mut pending = self.0.pending_delivery.borrow_mut();
        let mut queue = pending
            .get_mut(chat_id)
            .map(std::mem::take)
            .unwrap_or_default();
        queue.push(data);
        if queue.len() > MAX_PENDING_DELIVERY_FRAMES {
            queue.drain(..queue.len() - MAX_PENDING_DELIVERY_FRAMES);
        }
        map_set(&mut pending, chat_id, queue);
    }

    /// Sends what was kept for `chat_id` to its new socket.
    pub(super) fn flush_pending_delivery(&self, chat_id: &str, ws: &WsSocket) {
        let queue = {
            let mut pending = self.0.pending_delivery.borrow_mut();
            if pending.get(chat_id).is_none_or(Vec::is_empty) {
                return;
            }
            pending.remove(chat_id).unwrap_or_default()
        };
        for frame in queue {
            if !ws.is_open() {
                break;
            }
            self.send_json(ws, &frame);
        }
    }

    pub(super) fn send_json(&self, ws: &WsSocket, data: &Value) {
        ws.send(&stringify(data));
    }

    /// Whether the markdown left now, instead of waiting for the next reconnect.
    pub async fn send_markdown_delivered(&self, chat_id: &str, markdown: &JsString) -> bool {
        self.send_to_client(chat_id, text_frame("markdown", markdown.clone()))
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for WebChannel {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.send_to_client(chat_id, text_frame("text", text.clone()));
        Ok(())
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        let message_id = random_uuid();
        self.send_to_client(
            chat_id,
            object([
                ("type", "markdown".into()),
                ("text", markdown.clone().into()),
                ("messageId", message_id.as_str().into()),
            ]),
        );
        // The portal's feedback buttons send this id back.
        if let Some(attribution) = options.and_then(|options| options.response_attribution) {
            let port = self.0.feedback_port.borrow().clone();
            if let Some(port) = port {
                port.record_response(chat_id, &message_id, attribution);
            }
        }
        Ok(())
    }

    fn send_system_message<'a>(
        &'a self,
        chat_id: &'a str,
        text: &'a JsString,
    ) -> Option<sb_contracts::LocalFuture<'a, Result<(), AppError>>> {
        Some(Box::pin(async move {
            self.send_to_client(chat_id, text_frame("system", text.clone()));
            Ok(())
        }))
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelRichMessaging for WebChannel {
    async fn send_typing_indicator(&self, chat_id: &str) -> Result<(), AppError> {
        self.send_to_client(chat_id, typing_frame(true));
        Ok(())
    }

    fn send_typing_stop(&self, chat_id: &str) {
        self.send_to_client(chat_id, typing_frame(false));
    }

    async fn send_attachment(&self, chat_id: &str, attachment: Attachment) -> Result<(), AppError> {
        self.deliver_attachment(chat_id, attachment)
            .map_err(|error| AppError::new(error.message()))
    }
}

fn typing_frame(active: bool) -> Value {
    object([("type", "typing".into()), ("active", active.into())])
}

#[async_trait::async_trait(?Send)]
impl IChannelStreaming for WebChannel {
    async fn start_streaming_message(&self, chat_id: &str) -> Result<Option<String>, AppError> {
        let stream_id = random_uuid();
        map_set(
            &mut self.0.stream_sent_texts.borrow_mut(),
            &stream_id,
            JsString::new(),
        );
        map_set(
            &mut self.0.stream_chat_ids.borrow_mut(),
            &stream_id,
            chat_id.to_owned(),
        );
        self.send_to_client(
            chat_id,
            object([
                ("type", "stream_start".into()),
                ("streamId", stream_id.as_str().into()),
                ("text", "".into()),
            ]),
        );
        Ok(Some(stream_id))
    }

    async fn update_streaming_message(
        &self,
        chat_id: &str,
        stream_id: &str,
        accumulated_text: &JsString,
    ) -> Result<(), AppError> {
        // A delta only when the new text extends what the client has.
        let update = next_stream_update(
            self.0.stream_sent_texts.borrow().get(stream_id),
            accumulated_text,
        );
        let Some(update) = update else { return Ok(()) };
        let mut frame = Object::new();
        frame.insert("type", "stream_update");
        frame.insert("streamId", stream_id);
        match update {
            StreamUpdatePayload::Delta(delta) => frame.insert("delta", delta),
            StreamUpdatePayload::Text(text) => frame.insert("text", text),
        };
        if self.send_to_client(chat_id, Value::Object(frame)) {
            map_set(
                &mut self.0.stream_sent_texts.borrow_mut(),
                stream_id,
                accumulated_text.clone(),
            );
        } else {
            // Stream frames are not buffered: the next update must be whole.
            self.0.stream_sent_texts.borrow_mut().remove(stream_id);
        }
        Ok(())
    }

    async fn finalize_streaming_message(
        &self,
        chat_id: &str,
        stream_id: &str,
        final_text: &JsString,
    ) -> Result<(), AppError> {
        self.0.stream_sent_texts.borrow_mut().remove(stream_id);
        self.0.stream_chat_ids.borrow_mut().remove(stream_id);
        self.send_to_client(
            chat_id,
            object([
                ("type", "stream_end".into()),
                ("streamId", stream_id.into()),
                ("text", final_text.clone().into()),
            ]),
        );
        Ok(())
    }
}
