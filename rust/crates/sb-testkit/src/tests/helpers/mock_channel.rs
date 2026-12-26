//! `tests/helpers/mock-channel.ts`: a channel that keeps everything sent to it and plays the
//! user's messages.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver,
    IChannelRichMessaging, IChannelSender, IChannelStreaming, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::channels::channel_messages_interface::{
    Attachment, ChannelType, IncomingMessage,
};
use sb_js::JsString;
use sb_js::number::{fraction_digits_36, number_to_string};
use sb_rt::{date_now, start, yield_now};

use crate::error::TestkitError;
use crate::spy::Spy;

#[derive(Clone, Debug, PartialEq)]
pub struct MockChannelConfig {
    pub channel_type: ChannelType,
    pub name: String,
    pub supports_streaming: Option<bool>,
    pub supports_rich_messaging: Option<bool>,
    pub supports_interactivity: Option<bool>,
    pub auto_confirm: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageFormat {
    Plain,
    Markdown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CapturedMessage {
    pub chat_id: String,
    pub text: JsString,
    pub format: MessageFormat,
    /// Epoch milliseconds of the `Date`.
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CapturedConfirmation {
    pub chat_id: String,
    pub question: JsString,
    pub options: Vec<JsString>,
    pub details: Option<JsString>,
    pub response: JsString,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CapturedStream {
    pub chat_id: String,
    pub chunks: Vec<JsString>,
    pub finalized: bool,
}

/// What a sent message or a confirmation is given, and what a spy is told.
type Sent = Spy<(String, JsString), Result<(), AppError>>;
type StreamUpdate = Spy<(String, String, JsString), Result<(), AppError>>;

/// `MockChannelAdapter`.
pub struct MockChannelAdapter {
    pub name: String,
    pub channel_type: ChannelType,
    pub supports_streaming: bool,
    pub supports_rich_messaging: bool,
    pub supports_interactivity: bool,
    pub auto_confirm: bool,
    message_handler: RefCell<Option<MessageHandler>>,
    healthy: Cell<bool>,
    sent_messages: RefCell<Vec<CapturedMessage>>,
    sent_markdowns: RefCell<Vec<CapturedMessage>>,
    confirmations: RefCell<Vec<CapturedConfirmation>>,
    typing_indicators: RefCell<Vec<String>>,
    attachments: RefCell<Vec<(String, Attachment)>>,
    /// In the order of the original's `Map`.
    streams: RefCell<Vec<(String, CapturedStream)>>,
    /// `Math.random`, for the stream ids.
    random: RefCell<Rc<dyn Fn() -> f64>>,
    pub send_text_spy: Sent,
    pub send_markdown_spy: Sent,
    pub send_typing_indicator_spy: Spy<String, Result<(), AppError>>,
    pub request_confirmation_spy: Spy<ConfirmationRequest, Result<(), AppError>>,
    pub send_attachment_spy: Spy<(String, Attachment), Result<(), AppError>>,
    pub start_streaming_spy: Spy<String, Result<(), AppError>>,
    pub update_streaming_spy: StreamUpdate,
    pub finalize_streaming_spy: StreamUpdate,
}

fn math_random() -> f64 {
    let mut bytes = [0_u8; 8];
    // Without the system's randomness Node would not have started either.
    if let Err(error) = getrandom::fill(&mut bytes) {
        panic!("no random bytes: {error}");
    }
    (u64::from_le_bytes(bytes) >> 11) as f64 / (1_u64 << 53) as f64
}

fn contains(text: &JsString, needle: &JsString) -> bool {
    text.index_of(needle, 0).is_some()
}

impl MockChannelAdapter {
    pub fn new(config: MockChannelConfig) -> Self {
        Self {
            name: config.name,
            channel_type: config.channel_type,
            supports_streaming: config.supports_streaming.unwrap_or(false),
            supports_rich_messaging: config.supports_rich_messaging.unwrap_or(true),
            supports_interactivity: config.supports_interactivity.unwrap_or(true),
            auto_confirm: config.auto_confirm.unwrap_or(true),
            message_handler: RefCell::default(),
            healthy: Cell::new(true),
            sent_messages: RefCell::default(),
            sent_markdowns: RefCell::default(),
            confirmations: RefCell::default(),
            typing_indicators: RefCell::default(),
            attachments: RefCell::default(),
            streams: RefCell::default(),
            random: RefCell::new(Rc::new(math_random)),
            send_text_spy: Spy::new(|_| Ok(())),
            send_markdown_spy: Spy::new(|_| Ok(())),
            send_typing_indicator_spy: Spy::new(|_| Ok(())),
            request_confirmation_spy: Spy::new(|_| Ok(())),
            send_attachment_spy: Spy::new(|_| Ok(())),
            start_streaming_spy: Spy::new(|_| Ok(())),
            update_streaming_spy: Spy::new(|_| Ok(())),
            finalize_streaming_spy: Spy::new(|_| Ok(())),
        }
    }

    /// A test's `vi.spyOn(Math, "random")`.
    pub fn set_random(&self, random: impl Fn() -> f64 + 'static) {
        *self.random.borrow_mut() = Rc::new(random);
    }

    /// Plays a message of the user. `user_id` is `None` for the parameter's default.
    pub async fn simulate_incoming_message(
        &self,
        chat_id: &str,
        text: &JsString,
        user_id: Option<&str>,
        attachments: Option<Vec<Attachment>>,
        reply_to: Option<&str>,
    ) -> Result<(), AppError> {
        let Some(handler) = self.message_handler.borrow().clone() else {
            return Err(TestkitError::NoMessageHandler.into());
        };
        let message = IncomingMessage {
            channel_type: self.channel_type.clone(),
            chat_id: chat_id.to_owned(),
            conversation_id: None,
            monitor_scope: None,
            user_id: user_id.unwrap_or("test-user").to_owned(),
            text: text.clone(),
            attachments,
            reply_to: reply_to.map(str::to_owned),
            reply_token: None,
            timestamp: date_now(),
        };
        start(handler(message)).await
    }

    pub fn sent_messages(&self) -> Vec<CapturedMessage> {
        self.sent_messages.borrow().clone()
    }

    pub fn sent_markdowns(&self) -> Vec<CapturedMessage> {
        self.sent_markdowns.borrow().clone()
    }

    pub fn confirmations(&self) -> Vec<CapturedConfirmation> {
        self.confirmations.borrow().clone()
    }

    pub fn typing_indicators(&self) -> Vec<String> {
        self.typing_indicators.borrow().clone()
    }

    /// `(chatId, attachment)` of each.
    pub fn attachments(&self) -> Vec<(String, Attachment)> {
        self.attachments.borrow().clone()
    }

    /// `(streamId, stream)` in the order the streams were started.
    pub fn streams(&self) -> Vec<(String, CapturedStream)> {
        self.streams.borrow().clone()
    }

    pub fn get_messages_for_chat(&self, chat_id: &str) -> Vec<CapturedMessage> {
        for_chat(&self.sent_messages.borrow(), chat_id)
    }

    pub fn get_markdowns_for_chat(&self, chat_id: &str) -> Vec<CapturedMessage> {
        for_chat(&self.sent_markdowns.borrow(), chat_id)
    }

    pub fn has_message_containing(&self, text: &JsString, chat_id: Option<&str>) -> bool {
        containing(&self.sent_messages.borrow(), text, chat_id)
    }

    pub fn has_markdown_containing(&self, text: &JsString, chat_id: Option<&str>) -> bool {
        containing(&self.sent_markdowns.borrow(), text, chat_id)
    }

    pub fn get_last_markdown(&self, chat_id: &str) -> Option<CapturedMessage> {
        self.get_markdowns_for_chat(chat_id).pop()
    }

    /// Empties what was captured. The spies, the handler and the health stay.
    pub fn clear(&self) {
        self.sent_messages.borrow_mut().clear();
        self.sent_markdowns.borrow_mut().clear();
        self.confirmations.borrow_mut().clear();
        self.typing_indicators.borrow_mut().clear();
        self.attachments.borrow_mut().clear();
        self.streams.borrow_mut().clear();
    }

    pub fn assert_confirmation_requested(
        &self,
        expected_question: Option<&JsString>,
        expected_chat_id: Option<&str>,
    ) -> Result<(), TestkitError> {
        let confirmations = self.confirmations.borrow();
        if confirmations.is_empty() {
            return Err(TestkitError::NoConfirmation);
        }
        if let Some(expected) = expected_question.filter(|q| !q.is_empty())
            && !confirmations
                .iter()
                .any(|c| contains(&c.question, expected))
        {
            let got: Vec<String> = confirmations
                .iter()
                .map(|c| c.question.to_string_lossy())
                .collect();
            return Err(TestkitError::ConfirmationQuestion {
                expected: expected.to_string_lossy(),
                got: got.join(", "),
            });
        }
        if let Some(expected) = expected_chat_id.filter(|id| !id.is_empty())
            && !confirmations.iter().any(|c| c.chat_id == expected)
        {
            let got: Vec<&str> = confirmations.iter().map(|c| c.chat_id.as_str()).collect();
            return Err(TestkitError::ConfirmationChat {
                expected: expected.to_owned(),
                got: got.join(", "),
            });
        }
        Ok(())
    }

    fn with_stream(&self, stream_id: &str, change: impl FnOnce(&mut CapturedStream)) {
        if let Some((_, stream)) = self
            .streams
            .borrow_mut()
            .iter_mut()
            .find(|(id, _)| id == stream_id)
        {
            change(stream);
        }
    }
}

fn for_chat(messages: &[CapturedMessage], chat_id: &str) -> Vec<CapturedMessage> {
    messages
        .iter()
        .filter(|m| m.chat_id == chat_id)
        .cloned()
        .collect()
}

/// An empty chat id asks about every chat, as a falsy one does.
fn containing(messages: &[CapturedMessage], text: &JsString, chat_id: Option<&str>) -> bool {
    let chat_id = chat_id.filter(|id| !id.is_empty());
    messages
        .iter()
        .filter(|m| chat_id.is_none_or(|id| m.chat_id == id))
        .any(|m| contains(&m.text, text))
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for MockChannelAdapter {
    fn name(&self) -> String {
        self.name.clone()
    }

    async fn connect(&self) -> Result<(), AppError> {
        self.healthy.set(true);
        Ok(())
    }

    async fn disconnect(&self) -> Result<(), AppError> {
        self.message_handler.borrow_mut().take();
        self.healthy.set(false);
        Ok(())
    }

    fn is_healthy(&self) -> bool {
        self.healthy.get()
    }
}

impl IChannelReceiver for MockChannelAdapter {
    fn on_message(&self, handler: MessageHandler) {
        *self.message_handler.borrow_mut() = Some(handler);
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for MockChannelAdapter {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.sent_messages.borrow_mut().push(CapturedMessage {
            chat_id: chat_id.to_owned(),
            text: text.clone(),
            format: MessageFormat::Plain,
            timestamp: date_now(),
        });
        let spied = self.send_text_spy.call((chat_id.to_owned(), text.clone()));
        yield_now().await;
        spied
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.sent_markdowns.borrow_mut().push(CapturedMessage {
            chat_id: chat_id.to_owned(),
            text: markdown.clone(),
            format: MessageFormat::Markdown,
            timestamp: date_now(),
        });
        let spied = self
            .send_markdown_spy
            .call((chat_id.to_owned(), markdown.clone()));
        yield_now().await;
        spied
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelRichMessaging for MockChannelAdapter {
    async fn send_typing_indicator(&self, chat_id: &str) -> Result<(), AppError> {
        self.typing_indicators.borrow_mut().push(chat_id.to_owned());
        let spied = self.send_typing_indicator_spy.call(chat_id.to_owned());
        yield_now().await;
        spied
    }

    async fn send_attachment(&self, chat_id: &str, attachment: Attachment) -> Result<(), AppError> {
        self.attachments
            .borrow_mut()
            .push((chat_id.to_owned(), attachment.clone()));
        let spied = self
            .send_attachment_spy
            .call((chat_id.to_owned(), attachment));
        yield_now().await;
        spied
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for MockChannelAdapter {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        let response = JsString::from(if self.auto_confirm { "Yes" } else { "No" });
        self.confirmations.borrow_mut().push(CapturedConfirmation {
            chat_id: req.chat_id.clone(),
            question: req.question.clone(),
            options: req.options.clone(),
            details: req.details.clone(),
            response: response.clone(),
        });
        let spied = self.request_confirmation_spy.call(req);
        yield_now().await;
        spied?;
        Ok(response)
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelStreaming for MockChannelAdapter {
    async fn start_streaming_message(&self, chat_id: &str) -> Result<Option<String>, AppError> {
        if !self.supports_streaming {
            return Ok(None);
        }
        let now = date_now();
        let random = self.random.borrow().clone();
        // `Math.random().toString(36).substring(2, 9)`.
        let suffix: String = fraction_digits_36(random()).chars().take(7).collect();
        let stream_id = format!("stream-{}-{suffix}", number_to_string(now));
        let stream = CapturedStream {
            chat_id: chat_id.to_owned(),
            chunks: Vec::new(),
            finalized: false,
        };
        {
            let mut streams = self.streams.borrow_mut();
            match streams.iter_mut().find(|(id, _)| *id == stream_id) {
                Some(entry) => entry.1 = stream,
                None => streams.push((stream_id.clone(), stream)),
            }
        }
        let spied = self.start_streaming_spy.call(chat_id.to_owned());
        yield_now().await;
        spied?;
        Ok(Some(stream_id))
    }

    async fn update_streaming_message(
        &self,
        chat_id: &str,
        stream_id: &str,
        accumulated_text: &JsString,
    ) -> Result<(), AppError> {
        self.with_stream(stream_id, |stream| {
            stream.chunks.push(accumulated_text.clone());
        });
        let spied = self.update_streaming_spy.call((
            chat_id.to_owned(),
            stream_id.to_owned(),
            accumulated_text.clone(),
        ));
        yield_now().await;
        spied
    }

    async fn finalize_streaming_message(
        &self,
        chat_id: &str,
        stream_id: &str,
        final_text: &JsString,
    ) -> Result<(), AppError> {
        self.with_stream(stream_id, |stream| {
            stream.chunks.push(final_text.clone());
            stream.finalized = true;
        });
        let spied = self.finalize_streaming_spy.call((
            chat_id.to_owned(),
            stream_id.to_owned(),
            final_text.clone(),
        ));
        yield_now().await;
        spied
    }
}

impl Channel for MockChannelAdapter {
    fn streaming(&self) -> Option<&dyn IChannelStreaming> {
        self.supports_streaming
            .then_some(self as &dyn IChannelStreaming)
    }

    fn rich_messaging(&self) -> Option<&dyn IChannelRichMessaging> {
        self.supports_rich_messaging
            .then_some(self as &dyn IChannelRichMessaging)
    }

    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        self.supports_interactivity
            .then_some(self as &dyn IChannelInteractive)
    }
}

impl IChannelAdapter for MockChannelAdapter {}

/// `Partial<MockChannelConfig>`.
#[derive(Clone, Debug, Default)]
pub struct MockChannelOverrides {
    pub channel_type: Option<ChannelType>,
    pub name: Option<String>,
    pub supports_streaming: Option<bool>,
    pub supports_rich_messaging: Option<bool>,
    pub supports_interactivity: Option<bool>,
    pub auto_confirm: Option<bool>,
}

fn preset(
    channel_type: ChannelType,
    name: &str,
    config: MockChannelOverrides,
) -> Rc<MockChannelAdapter> {
    Rc::new(MockChannelAdapter::new(MockChannelConfig {
        channel_type: config.channel_type.unwrap_or(channel_type),
        name: config.name.unwrap_or_else(|| name.to_owned()),
        supports_streaming: config.supports_streaming.or(Some(true)),
        supports_rich_messaging: config.supports_rich_messaging.or(Some(true)),
        supports_interactivity: config.supports_interactivity.or(Some(true)),
        auto_confirm: config.auto_confirm.or(Some(true)),
    }))
}

pub fn create_mock_telegram_channel(config: MockChannelOverrides) -> Rc<MockChannelAdapter> {
    preset(ChannelType::Telegram, "mock-telegram", config)
}

pub fn create_mock_discord_channel(config: MockChannelOverrides) -> Rc<MockChannelAdapter> {
    preset(ChannelType::Discord, "mock-discord", config)
}
