//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub enum AttachmentType {
    File,
    Image,
    Document,
    Audio,
    Video,
}

#[derive(Clone)]
pub struct Attachment {
    pub r#type: crate::channels_channel_messages_interface::AttachmentType,
    pub name: String,
    pub url: Option<String>,
    pub data: Option<Vec<u8>>,
    pub mime_type: Option<String>,
    pub size: Option<f64>,
}

#[derive(Clone)]
pub struct IncomingMessage {
    pub channel_type: crate::channels_channel_messages_interface::ChannelType,
    pub chat_id: String,
    pub conversation_id: Option<String>,
    pub monitor_scope: Option<String>,
    pub user_id: String,
    pub text: String,
    pub attachments: Option<Vec<crate::channels_channel_messages_interface::Attachment>>,
    pub reply_to: Option<String>,
    pub reply_token: Option<String>,
    pub timestamp: f64,
}

#[derive(Clone)]
pub enum ChannelType {
    Telegram,
    Cli,
    Web,
    Discord,
    Slack,
    Teams,
}
