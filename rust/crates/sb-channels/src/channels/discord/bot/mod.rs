//! `channels/discord/bot.ts`: the Discord channel adapter.
//!
//! `DiscordChannel` talks to Discord through [`client::DiscordClient`], which stands where
//! `discord.js` does.

pub mod client;
mod confirmations;
mod gateway;
mod inbound;
mod outbound;
mod slash;
mod streaming;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver, IChannelSender,
    IChannelStreaming, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::learning::feedback::response_attribution::ResponseFeedbackPort;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::{Level, Meta, MetaValue, get_logger};
use sb_net::net::{SocketTransport, TlsTrust};
use sb_net::utils::media_processor::{
    DownloadedMedia, MediaNet, MediaValidationResult, download_media, mime_to_attachment_type,
    validate_magic_bytes, validate_media_attachment,
};
use sb_rt::{TimerHandle, start};
use sb_security::security::auth::AuthManager;

use client::{ClientOptions, DiscordClient};
use outbound::Queue;

use super::commands::SlashCommand;
use super::rate_limiter::{DiscordRateLimiter, RateLimitConfig};
use super::twilight::TwilightClient;
use crate::channels::hub::hub_channel::{HubMember, Optional};

/// `getLogger().<level>(message, meta)`, which throws where there is no logger.
pub(super) fn log<const N: usize>(
    level: Level,
    message: impl Into<JsString>,
    meta: [(&'static str, MetaValue); N],
) -> Result<(), AppError> {
    let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
    let meta: Meta = meta.into_iter().collect();
    // A transport that fails to take the line fails nothing here.
    let _ = logger.log(level, message, (N > 0).then_some(meta));
    Ok(())
}

/// What `media-processor.ts` gives the channel.
pub trait Media {
    fn mime_to_attachment_type(&self, mime_type: Option<&str>) -> String;
    fn validate_media_attachment(
        &self,
        mime_type: Option<&str>,
        size: f64,
        attachment_type: &str,
    ) -> MediaValidationResult;
    fn download_media<'a>(
        &'a self,
        url: &'a str,
    ) -> LocalFuture<'a, Result<Option<DownloadedMedia>, AppError>>;
    /// `false` where it throws: the channel's `catch` takes both the same way.
    fn validate_magic_bytes(&self, data: &[u8], mime_type: &str) -> Result<bool, AppError>;
}

/// The process's media functions.
pub struct ProcessMedia(MediaNet);

impl Default for ProcessMedia {
    fn default() -> Self {
        Self(MediaNet {
            transport: Rc::new(SocketTransport::new(TlsTrust::default())),
            resolver: None,
        })
    }
}

impl Media for ProcessMedia {
    fn mime_to_attachment_type(&self, mime_type: Option<&str>) -> String {
        mime_to_attachment_type(mime_type).to_owned()
    }

    fn validate_media_attachment(
        &self,
        mime_type: Option<&str>,
        size: f64,
        attachment_type: &str,
    ) -> MediaValidationResult {
        validate_media_attachment(mime_type, Some(size), attachment_type)
    }

    fn download_media<'a>(
        &'a self,
        url: &'a str,
    ) -> LocalFuture<'a, Result<Option<DownloadedMedia>, AppError>> {
        let (net, url) = (self.0.clone(), url.to_owned());
        Box::pin(async move {
            start(download_media(net, url, None))
                .await
                .map_err(|e| AppError::new(e.to_string()))
        })
    }

    fn validate_magic_bytes(&self, data: &[u8], mime_type: &str) -> Result<bool, AppError> {
        validate_magic_bytes(data, mime_type).map_err(|e| AppError::new(e.to_string()))
    }
}

/// What the channel reaches that is not its own.
#[derive(Clone)]
pub struct DiscordDeps {
    /// `new Client(options)`.
    pub client: Rc<dyn Fn(ClientOptions) -> Rc<dyn DiscordClient>>,
    pub media: Rc<dyn Media>,
    /// `crypto.randomUUID`.
    pub random_uuid: Rc<dyn Fn() -> String>,
    /// `process.uptime`.
    pub uptime: Rc<dyn Fn() -> f64>,
}

impl DiscordDeps {
    /// What the process has: the client over twilight, the media functions and random ids.
    /// `discord_host` stands in for `discord.com`, over plain HTTP.
    pub fn process(discord_host: Option<String>) -> Self {
        Self {
            client: Rc::new(move |options| {
                Rc::new(TwilightClient::new(options, discord_host.clone())) as Rc<dyn DiscordClient>
            }),
            media: Rc::new(ProcessMedia::default()),
            random_uuid: Rc::new(random_uuid),
            uptime: Rc::new(sb_rt::process_uptime),
        }
    }
}

/// `crypto.randomUUID()`.
fn random_uuid() -> String {
    let mut b = [0_u8; 16];
    // Without the system's randomness Node would not have started either.
    if let Err(error) = getrandom::fill(&mut b) {
        panic!("no random bytes for a UUID: {error}");
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|byte| format!("{byte:02x}")).collect();
    let part = |from: usize, to: usize| hex.get(from..to).unwrap_or_default().to_owned();
    format!(
        "{}-{}-{}-{}-{}",
        part(0, 8),
        part(8, 12),
        part(12, 16),
        part(16, 20),
        part(20, 32)
    )
}

/// The constructor's `options`.
#[derive(Clone, Debug, Default)]
pub struct DiscordOptions {
    pub guild_id: Option<String>,
    pub slash_commands: Vec<SlashCommand>,
}

#[derive(Default)]
struct State {
    handler: Option<MessageHandler>,
    pending_confirmations: LinkedHashMap<String, confirmations::Pending>,
    streaming_messages: LinkedHashMap<String, streaming::Stream>,
    /// The order in which streams were added, for a walk that sees later ones.
    stream_order: u64,
    /// Pending slash-command replies, by the interaction's token (its chat id without one).
    reply_callbacks: HashMap<String, slash::ReplyCallback>,
    /// Chat id to its pending reply tokens, oldest first.
    reply_tokens: HashMap<String, Vec<String>>,
    is_connected: bool,
    /// Set once `disconnect` runs, so that the reconnection backoff stops.
    shutting_down: bool,
    reconnect_timer: Option<TimerHandle>,
    reconnect_attempts: f64,
    queue_interval: Option<TimerHandle>,
    feedback_port: Option<Rc<dyn ResponseFeedbackPort>>,
}

struct Inner {
    token: String,
    auth: AuthManager,
    options: DiscordOptions,
    client: Rc<dyn DiscordClient>,
    media: Rc<dyn Media>,
    random_uuid: Rc<dyn Fn() -> String>,
    uptime: Rc<dyn Fn() -> f64>,
    rate_limiter: DiscordRateLimiter,
    queue: Queue,
    state: RefCell<State>,
}

/// A handle: clones are the same channel.
#[derive(Clone)]
pub struct DiscordChannel(Rc<Inner>);

impl DiscordChannel {
    /// Call on the spine: the queue's interval starts here.
    pub fn new(token: &str, auth: AuthManager, options: DiscordOptions, deps: DiscordDeps) -> Self {
        let rate_limiter = DiscordRateLimiter::new(RateLimitConfig::default());
        let channel = Rc::new_cyclic(|weak| {
            let queue = outbound::queue(weak.clone(), rate_limiter.clone());
            let client = (deps.client)(ClientOptions {
                // Guilds, GuildMessages, GuildMessageReactions, DirectMessages, MessageContent.
                intents: 1 | (1 << 9) | (1 << 10) | (1 << 12) | (1 << 15),
                // Channel, Message, Reaction: without them DMs and reactions on messages the bot
                // did not see are dropped.
                partials: vec![1, 3, 4],
                // Agent text can quote anything it read, so nothing in it may ping.
                allowed_mentions: match sb_js::json::parse(r#"{"parse":[],"repliedUser":true}"#) {
                    Ok(value) => value,
                    Err(_) => Value::Null,
                },
            });
            Inner {
                token: token.to_owned(),
                auth,
                options,
                client,
                media: deps.media,
                random_uuid: deps.random_uuid,
                uptime: deps.uptime,
                rate_limiter,
                queue,
                state: RefCell::default(),
            }
        });
        let channel = Self(channel);
        channel.setup_event_handlers();
        channel.start_queue_processor();
        channel
    }

    /// Discord chat ids are channel snowflakes: 17 to 20 digits.
    pub fn claims_chat_id(chat_id: &str) -> bool {
        (17..=20).contains(&sb_js::len16(chat_id)) && chat_id.bytes().all(|b| b.is_ascii_digit())
    }

    pub fn on_message(&self, handler: MessageHandler) {
        self.0.state.borrow_mut().handler = Some(handler);
    }

    /// Receives the learning feedback port (records responses, reports reactions).
    pub fn set_feedback_handler(&self, port: Option<Rc<dyn ResponseFeedbackPort>>) {
        self.0.state.borrow_mut().feedback_port = port;
    }

    pub fn is_healthy(&self) -> bool {
        self.0.state.borrow().is_connected && self.0.client.is_ready()
    }
}

/// What a test of the original reads through a private member.
#[cfg(any(test, feature = "test-hooks"))]
impl DiscordChannel {
    pub fn queue_len(&self) -> usize {
        self.0.queue.size()
    }

    pub fn retry_timer_count(&self) -> usize {
        self.0.queue.retry_timer_count()
    }

    pub fn pending_confirmation_ids(&self) -> Vec<String> {
        self.0
            .state
            .borrow()
            .pending_confirmations
            .keys()
            .cloned()
            .collect()
    }

    /// `processMessageQueue()`.
    pub fn process_message_queue(&self) -> impl std::future::Future<Output = ()> + use<> {
        self.0.queue.process_queue()
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for DiscordChannel {
    fn name(&self) -> String {
        "discord".to_owned()
    }

    async fn connect(&self) -> Result<(), AppError> {
        self.open().await
    }

    async fn disconnect(&self) -> Result<(), AppError> {
        self.close().await
    }

    fn is_healthy(&self) -> bool {
        DiscordChannel::is_healthy(self)
    }
}

impl IChannelReceiver for DiscordChannel {
    fn on_message(&self, handler: MessageHandler) {
        DiscordChannel::on_message(self, handler);
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for DiscordChannel {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.queue_text(chat_id, text).await
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.queue_markdown(chat_id, markdown, options).await
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for DiscordChannel {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        self.ask(req).await
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelStreaming for DiscordChannel {
    async fn start_streaming_message(&self, chat_id: &str) -> Result<Option<String>, AppError> {
        self.stream_start_message(chat_id).await
    }

    async fn update_streaming_message(
        &self,
        _chat_id: &str,
        stream_id: &str,
        accumulated_text: &JsString,
    ) -> Result<(), AppError> {
        self.stream_update_message(stream_id, accumulated_text)
            .await
    }

    async fn finalize_streaming_message(
        &self,
        _chat_id: &str,
        stream_id: &str,
        final_text: &JsString,
    ) -> Result<(), AppError> {
        self.stream_finalize_message(stream_id, final_text).await
    }
}

impl Channel for DiscordChannel {
    fn streaming(&self) -> Option<&dyn IChannelStreaming> {
        Some(self)
    }
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

impl IChannelAdapter for DiscordChannel {
    fn claims_chat_id(&self, chat_id: &str) -> Option<bool> {
        Some(DiscordChannel::claims_chat_id(chat_id))
    }

    fn set_feedback_handler(&self, port: Option<Rc<dyn ResponseFeedbackPort>>) {
        DiscordChannel::set_feedback_handler(self, port);
    }
}

impl HubMember for DiscordChannel {
    fn typing_indicator<'a>(&'a self, chat_id: &'a str) -> Optional<'a> {
        Some(Box::pin(self.send_typing_indicator(chat_id)))
    }
    fn stream_start<'a>(&'a self, chat_id: &'a str) -> Optional<'a, Option<String>> {
        Some(self.start_streaming_message(chat_id))
    }
    fn stream_update<'a>(
        &'a self,
        chat_id: &'a str,
        stream_id: &'a str,
        accumulated_text: &'a JsString,
    ) -> Optional<'a> {
        Some(self.update_streaming_message(chat_id, stream_id, accumulated_text))
    }
    fn stream_finalize<'a>(
        &'a self,
        chat_id: &'a str,
        stream_id: &'a str,
        final_text: &'a JsString,
    ) -> Optional<'a> {
        Some(self.finalize_streaming_message(chat_id, stream_id, final_text))
    }
}
