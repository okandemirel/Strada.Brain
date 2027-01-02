//! `channels/channel-core.interface.ts`. A capability the source tests with `typeof` is a method
//! of [`Channel`] that answers `None`, or a method of a sender that does.

use std::rc::Rc;

use sb_js::JsString;
use sb_js::json::Value;

use super::channel_interface::Channel;
use super::channel_messages_interface::{Attachment, IncomingMessage};
use crate::learning::feedback::response_attribution::ResponseAttribution;
use crate::{AppError, LocalFuture};

/// Per-send options of `sendMarkdown`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SendMarkdownOptions {
    /// This message is a run's final response: a channel that learns the sent message's id
    /// records the attribution under it.
    pub response_attribution: Option<ResponseAttribution>,
}

/// What all channels implement.
#[async_trait::async_trait(?Send)]
pub trait IChannelCore {
    fn name(&self) -> String;
    async fn connect(&self) -> Result<(), AppError>;
    async fn disconnect(&self) -> Result<(), AppError>;
    fn is_healthy(&self) -> bool;
}

pub type MessageHandler = Rc<dyn Fn(IncomingMessage) -> LocalFuture<'static, Result<(), AppError>>>;

pub trait IChannelReceiver {
    fn on_message(&self, handler: MessageHandler);
}

#[async_trait::async_trait(?Send)]
pub trait IChannelSender {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError>;

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError>;

    /// `sendSystemMessage?()`: `None` when the channel has none.
    fn send_system_message<'a>(
        &'a self,
        chat_id: &'a str,
        text: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<(), AppError>>> {
        let _ = (chat_id, text);
        None
    }

    /// `bindOwner?()`: `None` when the sender has none, `Some(None)` when it returns nothing.
    /// Only `Some(Some(true))` authorizes delivery.
    fn bind_owner(&self, chat_id: &str, channel_type: &str) -> Option<Option<bool>> {
        let _ = (chat_id, channel_type);
        None
    }
}

#[async_trait::async_trait(?Send)]
pub trait IChannelRichMessaging {
    async fn send_typing_indicator(&self, chat_id: &str) -> Result<(), AppError>;

    /// `sendTypingStop?()`.
    fn send_typing_stop(&self, chat_id: &str) {
        let _ = chat_id;
    }

    async fn send_attachment(&self, chat_id: &str, attachment: Attachment) -> Result<(), AppError>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConfirmationRequest {
    pub chat_id: String,
    pub user_id: Option<String>,
    pub question: JsString,
    pub options: Vec<JsString>,
    /// A text, or a list where `ask_user` was given one as its context: each channel words it
    /// as it does.
    pub details: Option<Value>,
}

#[async_trait::async_trait(?Send)]
pub trait IChannelInteractive {
    /// Asks the user and returns the selected option.
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError>;
}

#[async_trait::async_trait(?Send)]
pub trait IChannelStreaming {
    /// Returns a stream id for the updates.
    async fn start_streaming_message(&self, chat_id: &str) -> Result<Option<String>, AppError>;

    async fn update_streaming_message(
        &self,
        chat_id: &str,
        stream_id: &str,
        accumulated_text: &JsString,
    ) -> Result<(), AppError>;

    async fn finalize_streaming_message(
        &self,
        chat_id: &str,
        stream_id: &str,
        final_text: &JsString,
    ) -> Result<(), AppError>;
}

/// `None` also stands for a value that is not an object.
pub fn supports_streaming(channel: Option<&dyn Channel>) -> Option<&dyn IChannelStreaming> {
    channel?.streaming()
}

/// Both `sendTypingIndicator` and `sendAttachment`.
pub fn supports_rich_messaging(
    channel: Option<&dyn Channel>,
) -> Option<&dyn IChannelRichMessaging> {
    channel?.rich_messaging()
}

pub fn supports_interactivity(channel: Option<&dyn Channel>) -> Option<&dyn IChannelInteractive> {
    channel?.interactive()
}

/// Sends a system notice, as plain text on a channel without system messages. As with other async
/// calls of the port, the send starts when the future is first polled: `start` it at the call.
pub fn send_channel_notice<'a>(
    channel: &'a dyn IChannelSender,
    chat_id: &'a str,
    text: &'a JsString,
) -> LocalFuture<'a, Result<(), AppError>> {
    match channel.send_system_message(chat_id, text) {
        Some(sent) => sent,
        None => channel.send_text(chat_id, text),
    }
}
