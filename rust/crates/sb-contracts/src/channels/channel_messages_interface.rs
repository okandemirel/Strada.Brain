//! `channels/channel-messages.interface.ts`.

use sb_js::JsString;
use sb_log::{Meta, get_logger_safe};

use crate::str_union::str_union;

/// The channel a message or an agent belongs to. A stored task, checkpoint or agent row gives its
/// channel as plain text, which need not be one of the six: a daemon or goal run has its own.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ChannelType {
    Telegram,
    Cli,
    Web,
    Discord,
    Slack,
    Teams,
    /// Any other text; made by `From`, so that equal texts are equal values.
    Other(String),
}

impl ChannelType {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Telegram => "telegram",
            Self::Cli => "cli",
            Self::Web => "web",
            Self::Discord => "discord",
            Self::Slack => "slack",
            Self::Teams => "teams",
            Self::Other(text) => text,
        }
    }
}

impl From<&str> for ChannelType {
    fn from(text: &str) -> Self {
        match text {
            "telegram" => Self::Telegram,
            "cli" => Self::Cli,
            "web" => Self::Web,
            "discord" => Self::Discord,
            "slack" => Self::Slack,
            "teams" => Self::Teams,
            other => Self::Other(other.to_owned()),
        }
    }
}

impl std::fmt::Display for ChannelType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Hard cap for inbound user text across all channels (kept body plus marker).
pub const MAX_INCOMING_TEXT_LENGTH: usize = 16_000;

/// Room reserved inside the cap for the truncation marker.
const INBOUND_TRUNCATION_MARKER_RESERVE: usize = 200;

/// How much of an over-cap input survives.
pub const INBOUND_TEXT_KEEP_LENGTH: usize =
    MAX_INCOMING_TEXT_LENGTH - INBOUND_TRUNCATION_MARKER_RESERVE;

/// Caps inbound text; a cut says so in-band and in a warning.
pub fn limit_incoming_text(text: &JsString) -> JsString {
    if text.len() <= MAX_INCOMING_TEXT_LENGTH {
        return text.clone();
    }
    let mut out = text.slice(0, Some(INBOUND_TEXT_KEEP_LENGTH as i64));
    // Do not split a surrogate pair at the cap.
    if matches!(out.units().last(), Some(0xd800..=0xdbff)) {
        out = out.slice(0, Some(-1));
    }
    let dropped = text.len() - out.len();
    let mut meta = Meta::new();
    for (key, value) in [
        ("originalChars", text.len()),
        ("keptChars", out.len()),
        ("droppedChars", dropped),
        ("cap", MAX_INCOMING_TEXT_LENGTH),
    ] {
        meta.insert(key, sb_js::json::Value::Number(value as f64));
    }
    // A log call never fails its caller.
    let _ = get_logger_safe().warn("Inbound text truncated at the channel cap", Some(meta));
    out.push_str(&format!(
        "\n\n[TRUNCATED: {dropped} characters dropped by the {MAX_INCOMING_TEXT_LENGTH}-char \
         inbound limit; resend the remainder or attach it as a file]"
    ));
    out
}

str_union!(AttachmentType {
    File = "file",
    Image = "image",
    Document = "document",
    Audio = "audio",
    Video = "video",
});

#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub r#type: AttachmentType,
    pub name: String,
    pub url: Option<String>,
    pub data: Option<Vec<u8>>,
    pub mime_type: Option<String>,
    pub size: Option<f64>,
}

/// A message from any channel.
#[derive(Clone, Debug, PartialEq)]
pub struct IncomingMessage {
    pub channel_type: ChannelType,
    pub chat_id: String,
    /// Stable conversation identity when `chat_id` is transient.
    pub conversation_id: Option<String>,
    /// Whole-goal monitor scope; monitor events only.
    pub monitor_scope: Option<String>,
    pub user_id: String,
    pub text: JsString,
    pub attachments: Option<Vec<Attachment>>,
    pub reply_to: Option<String>,
    /// Opaque token correlating a reply to one inbound interaction.
    pub reply_token: Option<String>,
    /// Epoch milliseconds of the `Date`.
    pub timestamp: f64,
}
