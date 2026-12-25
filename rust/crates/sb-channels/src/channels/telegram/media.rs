//! A message with a file: download, checks, and what is said of a file that was not accepted.

use sb_contracts::AppError;
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage, limit_incoming_text,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::Level;
use sb_net::utils::media_processor::{
    DownloadedMedia, download_media, validate_magic_bytes, validate_media_attachment,
};
use sb_rt::{start, yield_now};

use super::channel::{TelegramChannel, log};
use super::inbound::{Ctx, text_of, truthy_text};
use super::polling::object;

const DOWNLOAD_FAILED: &str =
    "download failed (network error, or the file is over Telegram's bot download limit)";

/// The five kinds of message with a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MediaKind {
    Image,
    Document,
    Video,
    Audio,
}

impl MediaKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Document => "document",
            Self::Video => "video",
            Self::Audio => "audio",
        }
    }
}

/// What became of one file: accepted, refused with a reason, or none found.
enum Outcome {
    Accepted(Box<Attachment>),
    Refused(String),
    Nothing,
}

/// The `file_path` of a `getFile` answer, `None` for `undefined`.
fn file_path(file: &Value) -> Option<String> {
    match file.get("file_path") {
        Some(Value::Undefined) | None => None,
        Some(other) => Some(text_of(other)),
    }
}

/// `filePath?.split("/").pop() ?? fallback`.
fn base_name(path: Option<&str>, fallback: &str) -> String {
    path.map_or(fallback, |p| p.rsplit('/').next().unwrap_or(p))
        .to_owned()
}

impl TelegramChannel {
    /// `ctx.api.getFile(fileId)`.
    async fn get_file(&self, file_id: Option<&Value>) -> Result<Value, AppError> {
        let id = file_id.cloned().unwrap_or(Value::Undefined);
        Ok(self
            .api()
            .call("getFile", object([("file_id", id)]), None)
            .await?)
    }

    async fn download(&self, path: Option<&str>) -> Result<Option<DownloadedMedia>, AppError> {
        let url = format!(
            "https://api.telegram.org/file/bot{}/{}",
            self.0.token,
            path.unwrap_or("undefined")
        );
        start(download_media(self.0.media.clone(), url, None))
            .await
            .map_err(|e| AppError::new(e.to_string()))
    }

    /// Fetches and checks the file of `message`; `name` is what a failure names.
    async fn fetch(
        &self,
        kind: MediaKind,
        message: &Value,
        name: &mut String,
    ) -> Result<Outcome, AppError> {
        // Which field holds the file, and what names it when Telegram gives no path.
        let (file, fallback) = match kind {
            MediaKind::Image => (
                message
                    .get("photo")
                    .and_then(Value::as_array)
                    .and_then(<[Value]>::last),
                "photo.jpg",
            ),
            MediaKind::Document => (message.get("document"), "document"),
            MediaKind::Video => (message.get("video"), "video.mp4"),
            MediaKind::Audio => (
                message
                    .get("voice")
                    .filter(|v| !matches!(v, Value::Null | Value::Undefined))
                    .or_else(|| message.get("audio")),
                "audio.ogg",
            ),
        };
        let Some(file) = file.filter(|f| !matches!(f, Value::Null | Value::Undefined)) else {
            return Ok(Outcome::Nothing);
        };
        // The declared type of a document or a video; the others are what the download says.
        let declared = match kind {
            MediaKind::Document | MediaKind::Video => file
                .get("mime_type")
                .filter(|v| !matches!(v, Value::Null | Value::Undefined))
                .map(text_of),
            _ => None,
        };
        if kind == MediaKind::Document {
            // The document is named before it is asked for.
            *name = file
                .get("file_name")
                .filter(|v| !matches!(v, Value::Null | Value::Undefined))
                .map_or_else(|| "document".to_owned(), text_of);
        }
        let found = self.get_file(file.get("file_id")).await?;
        let path = file_path(&found);
        if kind != MediaKind::Document {
            *name = base_name(path.as_deref(), fallback);
        }
        let Some(downloaded) = self.download(path.as_deref()).await? else {
            return Ok(Outcome::Refused(DOWNLOAD_FAILED.to_owned()));
        };
        let mime = declared.unwrap_or_else(|| downloaded.mime_type.clone());
        let checked_as = match kind {
            MediaKind::Image => "image",
            MediaKind::Document => "document",
            MediaKind::Video => "video",
            MediaKind::Audio => "audio",
        };
        let validation = validate_media_attachment(Some(&mime), Some(downloaded.size), checked_as);
        if !validation.valid {
            let what = if kind == MediaKind::Image {
                "image"
            } else {
                checked_as
            };
            return Ok(Outcome::Refused(
                validation
                    .reason
                    .unwrap_or_else(|| format!("invalid {what}")),
            ));
        }
        if kind == MediaKind::Image
            && !validate_magic_bytes(&downloaded.data, &downloaded.mime_type)
                .map_err(|e| AppError::new(e.to_string()))?
        {
            return Ok(Outcome::Refused(
                "file content does not match its declared type".to_owned(),
            ));
        }
        let mime_type = if kind == MediaKind::Image && mime.is_empty() {
            "image/jpeg".to_owned()
        } else {
            mime
        };
        Ok(Outcome::Accepted(Box::new(Attachment {
            r#type: match kind {
                MediaKind::Image => AttachmentType::Image,
                MediaKind::Document => AttachmentType::Document,
                MediaKind::Video => AttachmentType::Video,
                MediaKind::Audio => AttachmentType::Audio,
            },
            name: name.clone(),
            url: None,
            data: Some(downloaded.data),
            mime_type: Some(mime_type),
            size: Some(downloaded.size),
        })))
    }

    pub(super) async fn route_media(&self, ctx: Ctx, kind: MediaKind) -> Result<(), AppError> {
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
        let Some(message) = ctx.message() else {
            yield_now().await;
            return Ok(());
        };

        let mut name = kind.name().to_owned();
        let mut attachments = Vec::new();
        // Why the file was not accepted, when one was there.
        let mut rejection = None;
        match self.fetch(kind, message, &mut name).await {
            Ok(Outcome::Accepted(attachment)) => attachments.push(*attachment),
            Ok(Outcome::Refused(reason)) => rejection = Some(reason),
            Ok(Outcome::Nothing) => {}
            Err(error) => {
                log(
                    Level::Warn,
                    "Failed to process media",
                    [
                        ("type", kind.name().into()),
                        ("error", error.message.as_str().into()),
                    ],
                )?;
                rejection = Some(format!(
                    "could not be fetched from Telegram ({})",
                    error.message
                ));
            }
        }

        let caption = message
            .get("caption")
            .filter(|v| !matches!(v, Value::Null | Value::Undefined))
            .map_or_else(JsString::new, |v| {
                v.as_str()
                    .cloned()
                    .unwrap_or_else(|| text_of(v).as_str().into())
            });

        if attachments.is_empty()
            && let Some(reason) = rejection
        {
            // The file never made it: say so, and do not forward a caption without it.
            log(
                Level::Warn,
                "Telegram: attachment rejected — message not forwarded",
                [
                    ("chatId", ctx.chat_id_text().into()),
                    ("mediaType", kind.name().into()),
                    ("name", name.as_str().into()),
                    ("reason", reason.as_str().into()),
                    ("captionLength", (caption.len() as f64).into()),
                ],
            )?;
            let and_caption = if caption.is_empty() {
                ""
            } else {
                " and neither was your caption"
            };
            let text = format!(
                "Your {} \"{name}\" was not accepted: {reason}. It was not sent to the \
                 brain{and_caption} — please resend it in a supported format (PDF, TXT or CSV \
                 for documents) or paste the text.",
                kind.name()
            );
            return self.reply(&ctx, &text, None).await;
        }

        let message = IncomingMessage {
            channel_type: ChannelType::Telegram,
            chat_id: ctx.chat_id_text(),
            conversation_id: None,
            monitor_scope: None,
            user_id,
            text: limit_incoming_text(&caption),
            attachments: (!attachments.is_empty()).then_some(attachments),
            reply_to: message
                .get("reply_to_message")
                .and_then(|r| r.get("message_id"))
                .and_then(truthy_text),
            reply_token: None,
            timestamp: ctx.timestamp(),
        };
        self.deliver(&ctx, message, true).await
    }
}
