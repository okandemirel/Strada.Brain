// What the recorder's `JSON.stringify` writes of the objects the channel hands out.

use sb_contracts::channels::channel_core_interface::SendMarkdownOptions;
use sb_contracts::channels::channel_interface::InstanceStanding;
use sb_contracts::channels::channel_messages_interface::{AttachmentType, IncomingMessage};
use sb_contracts::learning::feedback::response_attribution::{
    ReactionSource, ReactionTarget, ReactionType, ResponseAttribution,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_values::common::setup_contract::PostSetupBootstrapContext;

fn text(value: &str) -> Value {
    Value::from(value)
}

fn texts(values: &[String]) -> Value {
    Value::Array(values.iter().map(|v| text(v)).collect())
}

pub fn attribution(value: &ResponseAttribution) -> Value {
    let mut out = Object::new();
    out.insert("instinctIds", texts(&value.instinct_ids));
    out.insert("warnedRules", Value::Array(Vec::new()));
    Value::Object(out)
}

pub fn markdown_options(value: &Value) -> SendMarkdownOptions {
    let ids = value
        .get("responseAttribution")
        .and_then(|a| a.get("instinctIds"))
        .and_then(Value::as_array);
    SendMarkdownOptions {
        response_attribution: ids.map(|ids| ResponseAttribution {
            instinct_ids: ids
                .iter()
                .map(super::lossy)
                .collect(),
            ..ResponseAttribution::default()
        }),
    }
}

pub fn reaction(value: ReactionType) -> Value {
    text(value.as_str())
}

pub fn source(value: ReactionSource) -> Value {
    text(value.as_str())
}

pub fn target(value: &ReactionTarget) -> Value {
    let mut out = Object::new();
    out.insert("chatId", text(&value.chat_id));
    if let Some(message) = &value.message_ref {
        out.insert("messageRef", Value::from(message.clone()));
    }
    Value::Object(out)
}

pub fn bootstrap(value: &PostSetupBootstrapContext) -> Value {
    let mut out = Object::new();
    out.insert("chatId", text(&value.chat_id));
    out.insert("profileId", text(&value.profile_id));
    if let Some(token) = &value.profile_token {
        out.insert("profileToken", text(token));
    }
    Value::Object(out)
}

pub fn standing(value: Option<InstanceStanding>) -> Value {
    let Some(value) = value else {
        return Value::Null;
    };
    let mut facts = Object::new();
    facts.insert("shared", Value::Bool(value.facts.shared));
    if let Some(owner) = &value.facts.owner_profile_id {
        facts.insert("ownerProfileId", text(owner));
    }
    let mut out = Object::new();
    out.insert("facts", Value::Object(facts));
    out.insert("role", text(value.role.as_str()));
    Value::Object(out)
}

/// The members the recorder names, `attachments: null` where the message has none.
pub fn message(msg: &IncomingMessage, shown: JsString) -> Value {
    let attachments = msg.attachments.as_ref().map_or(Value::Null, |list| {
        Value::Array(
            list.iter()
                .map(|a| {
                    let mut out = Object::new();
                    out.insert(
                        "type",
                        text(match a.r#type {
                            AttachmentType::Image => "image",
                            AttachmentType::Video => "video",
                            AttachmentType::Audio => "audio",
                            AttachmentType::Document => "document",
                            AttachmentType::File => "file",
                        }),
                    );
                    out.insert("name", Value::from(a.name.clone()));
                    if let Some(mime) = &a.mime_type {
                        out.insert("mimeType", text(mime));
                    }
                    if let Some(size) = a.size {
                        out.insert("size", Value::from(size));
                    }
                    out.insert(
                        "data",
                        text(&base64(a.data.as_deref().unwrap_or_default())),
                    );
                    Value::Object(out)
                })
                .collect(),
        )
    });
    let mut out = Object::new();
    out.insert("channelType", text(msg.channel_type.as_str()));
    out.insert("chatId", text(&msg.chat_id));
    if let Some(conversation) = &msg.conversation_id {
        out.insert("conversationId", text(conversation));
    }
    out.insert("userId", text(&msg.user_id));
    out.insert("text", Value::String(shown));
    out.insert("attachments", attachments);
    Value::Object(out)
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}
