//! A Slack message on its way to the message handler.

use std::rc::Rc;

use sb_contracts::channels::attachment_rejection::{
    ATTACHMENT_CONTENT_MISMATCH, ATTACHMENT_DOWNLOAD_FAILED, RejectedAttachment,
    rejected_attachments_reply,
};
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage, limit_incoming_text,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::jsre::{RegExp, replace};
use sb_log::{Level, Meta};
use sb_net::utils::media_processor::{
    mime_to_attachment_type, validate_magic_bytes, validate_media_attachment,
};
use sb_rt::{start, try_all};

use super::chat_id::compose_slack_chat_id;
use super::lifecycle::{SlackChannel, error_meta, log};
use crate::channels::slack::blocks::object;
use crate::channels::slack::bolt::value::{is_truthy, read, to_text};
use crate::channels::slack::bolt::{BoltApp, Listener, MessageArgs, Say, SlackError, member};
use crate::channels::slack::commands::meta_of;
use crate::channels::slack::formatters::escape_slack_text;

/// A member as text, where it is a string that says something.
fn filled(value: &Value, key: &str) -> Option<String> {
    member(value, key)
        .as_str()
        .filter(|s| !s.is_empty())
        .map(JsString::to_string_lossy)
}

/// `file.name ?? file.id`.
fn shown_name(file: &Value) -> &Value {
    match member(file, "name") {
        Value::Undefined | Value::Null => member(file, "id"),
        name => name,
    }
}

impl SlackChannel {
    /// `registerEventHandlers`.
    pub(super) fn register_event_handlers(&self, app: &dyn BoltApp) {
        let this = self.clone();
        let messages: Listener<MessageArgs> = Rc::new(move |args| {
            let this = this.clone();
            Box::pin(async move {
                if let Err(error) = start(this.receive(args.message, args.say)).await {
                    let meta: Meta = [("error", Value::from(error.message))]
                        .into_iter()
                        .collect();
                    log(Level::Error, "Error handling Slack message", meta);
                }
                Ok(())
            })
        });
        app.message(messages);

        self.register_confirmation_handler(app);
        self.register_reaction_handlers(app);

        app.error(Rc::new(|error: SlackError| {
            Box::pin(async move {
                log(
                    Level::Error,
                    "Slack app error",
                    error_meta(&error.message, []),
                );
                Ok(())
            })
        }));
    }

    /// `handleIncomingMessage`.
    pub(crate) async fn receive(self, message: Value, say: Say) -> Result<(), SlackError> {
        // Any bot's message, this one's included.
        if is_truthy(member(&message, "bot_id")) {
            return Ok(());
        }
        // Edits, deletions and joins carry their payload elsewhere.
        match member(&message, "subtype") {
            Value::Undefined => {}
            Value::String(s) if *s == "file_share" => {}
            _ => return Ok(()),
        }

        let user_id = member(&message, "user").clone();
        let team = member(&message, "team");
        let team_id = if is_truthy(team) {
            team.clone()
        } else {
            Value::from("")
        };
        let as_text = |value: &Value| {
            value
                .as_str()
                .map(JsString::to_string_lossy)
                .unwrap_or_default()
        };

        if !self.workspace_allowed(&as_text(&team_id)) {
            log(
                Level::Warn,
                "Unauthorized workspace",
                meta_of([("teamId", team_id.clone()), ("userId", user_id.clone())]),
            );
            say("❌ This workspace is not authorized to use Strada Brain.".into()).await?;
            return Ok(());
        }
        if !self.user_allowed(&as_text(&user_id)) {
            log(
                Level::Warn,
                "Unauthorized user",
                meta_of([("userId", user_id.clone()), ("teamId", team_id)]),
            );
            say("❌ You are not authorized to use Strada Brain.".into()).await?;
            return Ok(());
        }

        let channel = member(&message, "channel").clone();
        let Some(user_id) = filled(&message, "user").filter(|_| is_truthy(&channel)) else {
            log(
                Level::Warn,
                "Missing channel or user info in message",
                Meta::new(),
            );
            return Ok(());
        };

        // The contracts carry text; the logs show what Slack sent.
        let channel_id = to_text(&channel);
        let thread = member(&message, "thread_ts").clone();
        let thread_ts =
            (!matches!(thread, Value::Undefined | Value::Null)).then(|| to_text(&thread));
        let mut text = match member(&message, "text") {
            Value::Undefined | Value::Null => JsString::new(),
            Value::String(text) => text.clone(),
            _ => return Err(SlackError::new("text.replace is not a function")),
        };

        let bot_user_id = self.0.state.borrow().bot_user_id.clone();
        if let Some(bot) = bot_user_id {
            let source: Vec<u16> = format!("<@{bot}>").encode_utf16().collect();
            let mut mention =
                RegExp::new(&source, "g").map_err(|e| SlackError::new(e.to_string()))?;
            let without = replace(text.units(), &mut mention, &[]);
            text = JsString::from_units(sb_js::trim_units(&without).to_vec());
        }

        let mut attachments: Vec<Attachment> = Vec::new();
        let mut rejected: Vec<RejectedAttachment> = Vec::new();
        // The names as the log has them: one that is undefined is left out.
        let mut names: Vec<Value> = Vec::new();

        if let Value::Array(files) = member(&message, "files") {
            // `url_private` needs the bot token; the downloads run side by side.
            let downloads = files
                .iter()
                .map(|file| start(self.clone().download(file.clone())))
                .collect();
            let results = try_all(downloads).await?;
            for (file, data) in results {
                let known = rejected.len();
                self.judge(&file, data, &mut attachments, &mut rejected)?;
                if rejected.len() > known {
                    names.push(shown_name(&file).clone());
                }
            }
        }

        if !rejected.is_empty() {
            let listed = rejected
                .iter()
                .zip(names)
                .map(|(r, name)| object([("name", name), ("reason", r.reason.clone().into())]))
                .collect();
            log(
                Level::Warn,
                "Slack: attachment rejected — message not forwarded",
                meta_of([
                    ("userId", user_id.as_str().into()),
                    ("channelId", channel.clone()),
                    ("rejected", Value::Array(listed)),
                    ("textLength", Value::from(text.len() as f64)),
                ]),
            );
            let reply = escape_slack_text(&rejected_attachments_reply(&rejected));
            let message = match Some(&thread).filter(|t| is_truthy(t)) {
                Some(thread) => {
                    let mut out = Object::new();
                    out.insert("text", reply);
                    out.insert("thread_ts", thread.clone());
                    Value::Object(out)
                }
                None => Value::String(reply),
            };
            say(message).await?;
            return Ok(());
        }

        if text.is_empty() && attachments.is_empty() {
            return Ok(());
        }

        // A thread is its own conversation.
        let timestamp = match member(&message, "ts") {
            Value::Undefined => f64::NAN,
            Value::Null | Value::Bool(false) => 0.0,
            Value::Bool(true) => 1000.0,
            ts => sb_js::number::to_number(&to_text(ts)) * 1000.0,
        };
        let incoming = IncomingMessage {
            channel_type: ChannelType::Slack,
            chat_id: match thread_ts.as_deref() {
                // An empty list is a thread, and its text is empty.
                Some("") if is_truthy(&thread) => format!("{channel_id}:"),
                thread_ts => {
                    compose_slack_chat_id(&channel_id, thread_ts.filter(|_| is_truthy(&thread)))
                }
            },
            conversation_id: Some(thread_ts.clone().unwrap_or_else(|| channel_id.clone())),
            monitor_scope: None,
            user_id: user_id.clone(),
            text: limit_incoming_text(&text),
            attachments: (!attachments.is_empty()).then_some(attachments),
            reply_to: thread_ts.clone(),
            reply_token: None,
            // `new Date` keeps whole milliseconds.
            timestamp: timestamp.trunc(),
        };

        log(
            Level::Debug,
            "Received Slack message",
            meta_of([
                ("userId", user_id.as_str().into()),
                ("channelId", channel.clone()),
                ("threadTs", thread),
                ("textLength", Value::from(text.len() as f64)),
            ]),
        );

        let handler = self.0.state.borrow().handler.clone();
        if let Some(handler) = handler
            && let Err(error) = start(handler(incoming)).await
        {
            log(
                Level::Error,
                "Error handling message",
                error_meta(&error.message, []),
            );
            say("❌ Sorry, I encountered an error processing your message.".into()).await?;
        }
        Ok(())
    }

    /// One file and, where Slack described it and it could be fetched, its bytes.
    async fn download(self, file: Value) -> Result<(Value, Option<Rc<[u8]>>), SlackError> {
        let token = &self.0.config.bot_token;
        read(&file, "name")?;
        let url = filled(&file, "url_private");
        let mut data = None;
        if let (Some(_), Some(_), Some(url), false) = (
            filled(&file, "name"),
            filled(&file, "mimetype"),
            url,
            token.is_empty(),
        ) {
            let headers = vec![("Authorization".to_owned(), format!("Bearer {token}"))];
            let downloaded = start((self.0.deps.download)(url, headers))
                .await
                .map_err(|e| SlackError::new(e.message))?;
            data = downloaded.map(|d| Rc::from(d.data));
        }
        Ok((file, data))
    }

    /// Takes the file as an attachment, or says why not.
    fn judge(
        &self,
        file: &Value,
        data: Option<Rc<[u8]>>,
        attachments: &mut Vec<Attachment>,
        rejected: &mut Vec<RejectedAttachment>,
    ) -> Result<(), SlackError> {
        let name = member(file, "name");
        let mime = filled(file, "mimetype");
        let (Some(named), Some(mime)) = (name.as_str().filter(|n| !n.is_empty()), mime) else {
            let shown = shown_name(file);
            rejected.push(RejectedAttachment {
                name: shown
                    .as_str()
                    .cloned()
                    .unwrap_or_else(|| JsString::from("undefined")),
                reason: "Slack did not give the bot this file's name and type".into(),
            });
            return Ok(());
        };
        let mut refuse = |reason: JsString| {
            rejected.push(RejectedAttachment {
                name: named.clone(),
                reason,
            });
        };
        let kind = mime_to_attachment_type(Some(&mime));
        let size = data
            .as_ref()
            .map(|d| d.len() as f64)
            .or_else(|| member(file, "size").as_number())
            .unwrap_or(0.0);
        let verdict = validate_media_attachment(Some(&mime), Some(size), kind);
        if !verdict.valid {
            refuse(
                verdict
                    .reason
                    .unwrap_or_else(|| "unsupported file".to_owned())
                    .into(),
            );
            return Ok(());
        }
        if let Some(data) = &data
            && !validate_magic_bytes(data, &mime).map_err(|e| SlackError::new(e.to_string()))?
        {
            refuse(ATTACHMENT_CONTENT_MISMATCH.into());
            return Ok(());
        }
        // A document is read only from its bytes.
        if kind == "document" && data.is_none() {
            refuse(ATTACHMENT_DOWNLOAD_FAILED.into());
            return Ok(());
        }
        attachments.push(Attachment {
            r#type: match kind {
                "image" => AttachmentType::Image,
                "video" => AttachmentType::Video,
                "audio" => AttachmentType::Audio,
                _ => AttachmentType::Document,
            },
            name: named.to_string_lossy(),
            url: member(file, "url_private")
                .as_str()
                .map(JsString::to_string_lossy),
            data: data.map(|d| d.to_vec()),
            mime_type: Some(mime),
            size: Some(size),
        });
        Ok(())
    }
}
