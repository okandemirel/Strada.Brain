//! `message`: a line of chat, with its files.

use std::rc::Rc;

use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, limit_incoming_text,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_net::utils::media_processor::{
    normalize_mime_type, validate_magic_bytes, validate_media_attachment,
};
use sb_rt::start;
use sb_values::utils::error_messages::{Thrown, classify_error_message};

use super::super::super::node_bytes::base64_decode;
use super::super::protocol::is_frontend_placeholder_text;
use super::super::{Client, WebChannel, object};
use super::{Handled, incoming, string_or_empty, to_text, trimmed, truthy};

/// Attachments per message.
const MAX_ATTACHMENTS: usize = 5;
static UNDEFINED: Value = Value::Undefined;

/// `!rawAttachments || rawAttachments.length === 0`.
fn has_no_attachments(raw: Option<&Value>) -> bool {
    match raw {
        Some(Value::Array(list)) => list.is_empty(),
        Some(Value::Object(object)) => {
            matches!(object.get("length"), Some(Value::Number(n)) if *n == 0.0)
        }
        other => !truthy(other),
    }
}

/// `String.prototype.replace(/[/\\:*?"<>|]/g, "_").slice(0, 255)`. A surrogate that the cut
/// leaves alone becomes U+FFFD: an attachment's name is UTF-8.
fn safe_name(name: &JsString) -> String {
    let units = name
        .units()
        .iter()
        .map(|&unit| match u8::try_from(unit) {
            Ok(b'/' | b'\\' | b':' | b'*' | b'?' | b'"' | b'<' | b'>' | b'|') => u16::from(b'_'),
            _ => unit,
        })
        .take(255)
        .collect();
    JsString::from_units(units).to_string_lossy()
}

impl WebChannel {
    fn reject_file(&self, chat_id: &str, name: &Value, reason: &str) -> Handled {
        let mut text = JsString::from("File \"");
        if truthy(Some(name)) {
            text.push(&to_text(name)?);
        } else {
            text.push_str("attachment");
        }
        text.push_str("\" was rejected: ");
        text.push_str(reason);
        text.push_str(".");
        self.send_to_client(chat_id, super::text_frame("text", text));
        Ok(())
    }

    /// The accepted files of a message; each refused one is answered.
    fn read_attachments(&self, chat_id: &str, list: &[Value]) -> Result<Vec<Attachment>, String> {
        const REFUSED: &str = "unsupported format or invalid content";
        let mut attachments = Vec::new();
        for raw in list.iter().take(MAX_ATTACHMENTS) {
            if matches!(raw, Value::Null) {
                return Err("Cannot read properties of null (reading 'mimeType')".to_owned());
            }
            // The portal sends `type`.
            let declared = match raw.get("mimeType") {
                value if truthy(value) => value,
                _ => raw.get("type"),
            };
            let mime_type = normalize_mime_type(
                declared
                    .and_then(Value::as_str)
                    .map(JsString::to_string_lossy)
                    .as_deref(),
            );
            let name = raw.get("name").unwrap_or(&UNDEFINED);
            let Some(mime_type) = mime_type.filter(|_| truthy(Some(name))) else {
                continue;
            };
            // Size comes from the decoded bytes only.
            let data = raw
                .get("data")
                .and_then(Value::as_str)
                .map(|data| base64_decode(data.units()));
            let Some(data) = data.filter(|data| !data.is_empty()) else {
                self.reject_file(chat_id, name, REFUSED)?;
                continue;
            };
            let size = data.len() as f64;
            let (kind, attachment_type) = if mime_type.starts_with("image/") {
                ("image", AttachmentType::Image)
            } else if mime_type.starts_with("video/") {
                ("video", AttachmentType::Video)
            } else if mime_type.starts_with("audio/") {
                ("audio", AttachmentType::Audio)
            } else {
                ("file", AttachmentType::File)
            };
            let validation = validate_media_attachment(Some(&mime_type), Some(size), kind);
            if !validation.valid {
                let reason = validation.reason.as_deref().unwrap_or(REFUSED);
                self.reject_file(chat_id, name, reason)?;
                continue;
            }
            if !validate_magic_bytes(&data, &mime_type).map_err(|e| e.to_string())? {
                self.reject_file(chat_id, name, REFUSED)?;
                continue;
            }
            attachments.push(Attachment {
                r#type: attachment_type,
                name: name
                    .as_str()
                    .map_or_else(|| "unnamed".to_owned(), safe_name),
                url: None,
                data: Some(data),
                mime_type: Some(mime_type),
                size: Some(size),
            });
        }
        Ok(attachments)
    }

    pub(super) async fn on_chat_message(
        self,
        chat_id: String,
        client: Option<Rc<Client>>,
        data: Value,
    ) -> Handled {
        let text = trimmed(string_or_empty(&data, "text")?.units());
        let client_message_id = data
            .get("clientMessageId")
            .and_then(Value::as_str)
            .map(|id| trimmed(id.units()))
            .unwrap_or_default();
        let raw = data.get("attachments");

        if text.is_empty() && has_no_attachments(raw) {
            return Ok(());
        }
        if self.0.handler.borrow().is_none() {
            return Ok(());
        }

        let attachments = match raw {
            Some(Value::Array(list)) => self.read_attachments(&chat_id, list)?,
            _ => Vec::new(),
        };

        // Acknowledged after the files were checked.
        if !client_message_id.is_empty() {
            self.send_to_client(
                &chat_id,
                object([
                    ("type", "message_received".into()),
                    ("clientMessageId", client_message_id.into()),
                ]),
            );
        }

        let normalized = limit_incoming_text(&text);
        if normalized.is_empty() && attachments.is_empty() {
            return Ok(());
        }
        // A privileged command typed as text is authorized like its control frame.
        if !normalized.is_empty()
            && !start(
                self.clone()
                    .allow_chat_command(chat_id.clone(), normalized.clone()),
            )
            .await
        {
            return Ok(());
        }
        if attachments.is_empty() && is_frontend_placeholder_text(&normalized) {
            return Ok(());
        }

        let mut msg = incoming(&chat_id, client.as_deref(), normalized);
        msg.attachments = (!attachments.is_empty()).then_some(attachments);
        // An identity that sent a message is never pruned as abandoned.
        if let Some(client) = client.filter(|client| client.session_initialized.get()) {
            let sender = client.profile_id.borrow().clone();
            self.record_identity_activity(self.0.identity_store.mark_messaged(&sender));
        }
        self.dispatch(msg, |error| {
            let message = JsString::from(error.message.as_str());
            classify_error_message(Thrown::Error(&message)).unwrap_or_default()
        });
        Ok(())
    }
}
