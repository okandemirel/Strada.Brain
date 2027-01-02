//! Messages and reactions coming in, and who may send them.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::attachment_rejection::{
    ATTACHMENT_CONTENT_MISMATCH, ATTACHMENT_DOWNLOAD_FAILED, RejectedAttachment,
    rejected_attachments_reply,
};
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage, limit_incoming_text,
};
use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::{Level, MetaValue};
use sb_rt::start;
use sb_values::utils::error_messages::{Thrown, classify_error_message};

use super::client::{DiscordMessage, Guild, MessageActions, Reaction};
use super::{DiscordChannel, log};

const NOT_READY: &str = "Brain is not ready yet. Please try again later.";

/// `classifyErrorMessage(error)` of an `Error`.
pub(super) fn classify(error: &AppError) -> Result<JsString, AppError> {
    let message = JsString::from(error.message.as_str());
    classify_error_message(Thrown::Error(&message))
        .map_err(|e| AppError::new(e.message.to_string()))
}

/// `await message.reply(content)`.
async fn reply(actions: &Rc<dyn MessageActions>, content: JsString) -> Result<(), AppError> {
    let actions = actions.clone();
    start(async move { actions.reply(content).await }).await
}

impl DiscordChannel {
    /// The message allowlist. `roles` is what `extractRoleIds` reads from a member.
    pub(super) fn is_allowed(
        &self,
        user_id: &str,
        roles: Option<&[String]>,
    ) -> Result<bool, AppError> {
        self.0
            .auth
            .is_discord_user_allowed(user_id, roles.unwrap_or_default())
            .map_err(|e| AppError::new(e.to_string()))
    }

    pub(super) async fn on_message_create(self, message: Rc<DiscordMessage>) {
        let handled = self.message_create(&message).await;
        if let Err(error) = handled {
            // What the log itself throws has nowhere to go.
            let _ = log(
                Level::Error,
                "Error handling Discord message",
                [
                    ("error", error.message.into()),
                    ("userId", message.author_id.as_str().into()),
                    ("channelId", message.channel_id.as_str().into()),
                ],
            );
        }
    }

    async fn message_create(&self, message: &Rc<DiscordMessage>) -> Result<(), AppError> {
        if message.author_bot {
            return Ok(());
        }
        if !self.is_allowed(&message.author_id, message.member_roles.as_deref())? {
            let text = "You are not authorized to use Strada Brain. Contact the administrator.";
            return reply(&message.actions, JsString::from(text)).await;
        }
        if message.content.units().first() == Some(&u16::from(b'/')) {
            return Ok(());
        }
        start(self.clone().handle_regular_message(message.clone())).await
    }

    async fn handle_regular_message(self, message: Rc<DiscordMessage>) -> Result<(), AppError> {
        let Some(handler) = self.0.state.borrow().handler.clone() else {
            return reply(&message.actions, JsString::from(NOT_READY)).await;
        };

        let mut attachments: Vec<Attachment> = Vec::new();
        let mut rejected: Vec<RejectedAttachment> = Vec::new();
        for attachment in &message.attachments {
            let media = self.0.media.clone();
            let name = attachment.name.clone();
            let name = name.unwrap_or_else(|| "attachment".to_owned());
            let content_type = attachment.content_type.as_deref();
            let kind = media.mime_to_attachment_type(content_type);
            let valid = media.validate_media_attachment(content_type, attachment.size, &kind);
            if !valid.valid {
                rejected.push(RejectedAttachment {
                    name: JsString::from(name.as_str()),
                    reason: JsString::from(valid.reason.as_deref().unwrap_or("unsupported file")),
                });
                continue;
            }

            let mut data = None;
            let mut missing = ATTACHMENT_DOWNLOAD_FAILED;
            // Images and audio still work from the public URL; a document is read only from
            // its bytes.
            if matches!(kind.as_str(), "image" | "audio" | "document") && !attachment.url.is_empty()
            {
                let (url, download) = (attachment.url.clone(), media.clone());
                let downloaded = start(async move { download.download_media(&url).await }).await;
                // A download or a check that throws is not critical: the URL remains.
                if let Ok(Some(found)) = downloaded {
                    match media.validate_magic_bytes(&found.data, &found.mime_type) {
                        Ok(true) => data = Some(found.data),
                        Ok(false) => missing = ATTACHMENT_CONTENT_MISMATCH,
                        Err(_) => {}
                    }
                }
            }
            if kind == "document" && data.is_none() {
                rejected.push(RejectedAttachment {
                    name: JsString::from(name.as_str()),
                    reason: JsString::from(missing),
                });
                continue;
            }

            attachments.push(Attachment {
                r#type: AttachmentType::parse(&kind).unwrap_or(AttachmentType::Document),
                name: JsString::from(name.as_str()),
                url: Some(attachment.url.clone()),
                mime_type: attachment.content_type.clone(),
                size: Some(attachment.size),
                data,
            });
        }

        if !rejected.is_empty() {
            let listed = rejected
                .iter()
                .map(|file| {
                    let members = [
                        ("name", Value::String(file.name.clone())),
                        ("reason", Value::String(file.reason.clone())),
                    ];
                    Value::Object(members.into_iter().collect::<Object>())
                })
                .collect();
            log(
                Level::Warn,
                "Discord: attachment rejected — message not forwarded",
                [
                    ("chatId", message.channel_id.as_str().into()),
                    ("rejected", MetaValue::Data(Value::Array(listed))),
                    ("textLength", (message.content.len() as f64).into()),
                ],
            )?;
            let text = rejected_attachments_reply(&rejected);
            return reply(&message.actions, text).await;
        }

        let incoming = IncomingMessage {
            channel_type: ChannelType::Discord,
            chat_id: message.channel_id.clone(),
            conversation_id: None,
            monitor_scope: None,
            user_id: message.author_id.clone(),
            text: limit_incoming_text(&message.content),
            attachments: (!attachments.is_empty()).then_some(attachments),
            reply_to: message.reference_message_id.clone(),
            reply_token: None,
            timestamp: message.created_at,
        };
        let chat_id = incoming.chat_id.clone();

        let delivered = async {
            let actions = message.actions.clone();
            if actions.channel_is_text_based() && actions.channel_has_send_typing() {
                start(async move { actions.send_typing().await }).await?;
            }
            start(handler(incoming)).await
        }
        .await;
        if let Err(error) = delivered {
            log(
                Level::Error,
                "Error handling Discord message",
                [
                    ("chatId", chat_id.into()),
                    ("error", error.message.as_str().into()),
                ],
            )?;
            let text = classify(&error)?;
            return reply(&message.actions, text).await;
        }
        Ok(())
    }

    /// Feedback by emoji reaction (thumbs up or down).
    pub(super) async fn on_reaction_add(
        self,
        reaction: Rc<dyn Reaction>,
        user_id: String,
        user_bot: bool,
    ) {
        if let Err(error) = self.reaction_add(reaction, user_id, user_bot).await {
            let _ = log(
                Level::Debug,
                "Error handling reaction feedback",
                [("error", error.message.into())],
            );
        }
    }

    async fn reaction_add(
        &self,
        reaction: Rc<dyn Reaction>,
        user_id: String,
        user_bot: bool,
    ) -> Result<(), AppError> {
        if user_bot {
            return Ok(());
        }
        let Some(port) = self.0.state.borrow().feedback_port.clone() else {
            return Ok(());
        };

        // A reaction on a message that was not cached arrives partial.
        if reaction.partial() {
            let partial = reaction.clone();
            if start(async move { partial.fetch().await }).await.is_err() {
                return Ok(());
            }
        }

        let kind = match reaction.emoji_name().as_deref() {
            Some("\u{1f44d}" | "thumbsup") => ReactionType::ThumbsUp,
            Some("\u{1f44e}" | "thumbsdown") => ReactionType::ThumbsDown,
            _ => return Ok(()),
        };

        // It moves learned confidence, so only someone the channel accepts counts.
        let allowed = start(
            self.clone()
                .reacting_user_allowed(reaction.guild(), user_id.clone()),
        );
        if !allowed.await? {
            return Ok(());
        }

        port.react(
            kind,
            ReactionTarget {
                chat_id: reaction.channel_id(),
                message_ref: Some(reaction.message_id()),
            },
            Some(&user_id),
            ReactionSource::Reaction,
        );
        Ok(())
    }

    /// An event carries a user, not a member, so a role allowlist looks the member up.
    async fn reacting_user_allowed(
        self,
        guild: Option<Rc<dyn Guild>>,
        user_id: String,
    ) -> Result<bool, AppError> {
        if self.0.auth.is_discord_id_allowed(&user_id) {
            return Ok(true);
        }
        let mut roles = guild.as_ref().and_then(|g| g.cached_member(&user_id));
        if roles.is_none()
            && let Some(guild) = guild
        {
            let id = user_id.clone();
            // An unknown member has no roles to grant access.
            roles = start(async move { guild.fetch_member(&id).await })
                .await
                .ok();
        }
        self.is_allowed(&user_id, roles.as_deref())
    }
}
