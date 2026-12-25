//! `TelegramChannel`: construction, the command menu, long polling with recovery, shutdown.

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::channels::channel_core_interface::{
    ConfirmationRequest, IChannelCore, IChannelInteractive, IChannelReceiver, IChannelSender,
    IChannelStreaming, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::channels::confirmation_payload::CONFIRMATION_NOT_ANSWERED;
use sb_contracts::learning::feedback::response_attribution::ResponseFeedbackPort;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::jsre::RegExp;
use sb_log::{Level, Meta, MetaValue, get_logger};
use sb_net::net::{SocketTransport, TlsTrust};
use sb_net::utils::media_processor::{DownloadedMedia, MediaNet, download_media};
use sb_rt::{Task, Thrown, TimerHandle, detach, set_timeout, start};
use sb_security::security::auth::AuthManager;
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};

use super::client::{BotApi, HttpBotApi, TELEGRAM_API_ROOT};
use super::confirmations::Pending;
use super::polling::{Bot, object};
use crate::channels::hub::hub_channel::{HubMember, Optional};

/// The command menu. Every entry is a command the daemon handles.
pub const TELEGRAM_MENU_COMMANDS: [(&str, &str); 15] = [
    ("start", "Start Strada Brain"),
    (
        "campaign",
        "Measured build status: milestones, attempts, time box, guardian",
    ),
    (
        "measure",
        "Delivery-gate measurement of the project right now",
    ),
    (
        "guardian",
        "Real-tree guardian: last compile verdict and fix task",
    ),
    ("status", "Active tasks"),
    ("tasks", "Recent tasks"),
    ("cancel", "Cancel a running task"),
    ("goal", "Start or list goals"),
    ("autonomous", "Toggle autonomous mode (on/off/status)"),
    ("model", "Provider routing (list/reset/provider-name)"),
    ("daemon", "Daemon status and controls"),
    ("retry", "Retry the last failed task"),
    ("continue", "Continue the last task"),
    ("feedback", "Give feedback on the last response (up/down)"),
    ("help", "Full command list"),
];

/// `rateLimitConfig`, of which only the two message limits are read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TelegramRateLimit {
    pub messages_per_minute: Option<f64>,
    pub messages_per_hour: Option<f64>,
}

/// `downloadMedia`, taking the URL.
pub type Download =
    Rc<dyn Fn(String) -> LocalFuture<'static, Result<Option<DownloadedMedia>, AppError>>>;

/// `downloadMedia` over the network.
fn process_download() -> Download {
    let net = MediaNet {
        transport: Rc::new(SocketTransport::new(TlsTrust::default())),
        resolver: None,
    };
    Rc::new(move |url| {
        let net = net.clone();
        Box::pin(async move {
            start(download_media(net, url, None))
                .await
                .map_err(|e| AppError::new(e.to_string()))
        })
    })
}

/// What the channel reaches that is not its own.
#[derive(Clone)]
pub struct TelegramDeps {
    pub api: Rc<dyn BotApi>,
    /// `downloadMedia(url)`.
    pub download: Download,
    /// `crypto.randomUUID`.
    pub random_uuid: Rc<dyn Fn() -> String>,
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

impl TelegramDeps {
    /// What the process reaches.
    pub fn process(token: &str) -> Result<Self, AppError> {
        Ok(Self {
            api: Rc::new(HttpBotApi::new(token, TELEGRAM_API_ROOT)?),
            download: process_download(),
            random_uuid: Rc::new(random_uuid),
        })
    }
}

/// The tail of one chat's chain of work.
pub(super) struct Tail {
    pub id: u64,
    pub settled: Task<()>,
}

#[derive(Default)]
pub(super) struct State {
    pub handler: Option<MessageHandler>,
    pub pending: LinkedHashMap<String, Pending>,
    pub feedback_port: Option<Rc<dyn ResponseFeedbackPort>>,
    pub send_chains: HashMap<String, Tail>,
    pub inbound_chains: HashMap<String, Tail>,
    pub last_tail: u64,
    polling_alive: bool,
    retry_timer: Option<TimerHandle>,
    retry_ms: f64,
    disconnected: bool,
}

pub(super) struct Inner {
    pub token: String,
    pub bot: Bot,
    pub auth: Rc<AuthManager>,
    pub limiter: RateLimiter,
    pub download: Download,
    pub random_uuid: Rc<dyn Fn() -> String>,
    pub state: RefCell<State>,
}

/// A handle: clones are the same channel.
#[derive(Clone)]
pub struct TelegramChannel(pub(super) Rc<Inner>);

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

impl TelegramChannel {
    pub fn new(
        token: &str,
        auth: Rc<AuthManager>,
        rate_limit: TelegramRateLimit,
        deps: TelegramDeps,
    ) -> Result<Self, AppError> {
        if token.is_empty() {
            return Err(AppError::new("Empty token!"));
        }
        let limiter = RateLimiter::new(
            RateLimitOptions {
                messages_per_minute: Some(rate_limit.messages_per_minute.unwrap_or(20.0)),
                messages_per_hour: Some(rate_limit.messages_per_hour.unwrap_or(200.0)),
                ..RateLimitOptions::default()
            },
            None,
        )
        .map_err(|e| AppError::new(e.to_string()))?;
        // `setupMiddleware` asks for the logger.
        get_logger().map_err(|e| AppError::new(e.to_string()))?;
        let channel = Self(Rc::new(Inner {
            token: token.to_owned(),
            bot: Bot::new(deps.api),
            auth,
            limiter,
            download: deps.download,
            random_uuid: deps.random_uuid,
            state: RefCell::new(State {
                retry_ms: 30_000.0,
                ..State::default()
            }),
        }));
        channel.setup_handlers();
        Ok(channel)
    }

    pub(super) fn api(&self) -> Rc<dyn BotApi> {
        self.0.bot.api()
    }

    /// Telegram chat ids are integers of at most 52 significant bits.
    pub fn claims(&self, chat_id: &str) -> bool {
        let digits = chat_id.strip_prefix('-').unwrap_or(chat_id);
        !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && sb_js::number::to_number(chat_id).abs() <= 9_007_199_254_740_991.0
    }

    fn open(&self) -> impl Future<Output = Result<(), AppError>> + use<> {
        let this = self.clone();
        async move {
            log(Level::Info, "Starting Telegram bot...", [])?;
            let commands = TELEGRAM_MENU_COMMANDS
                .iter()
                .map(|(command, description)| {
                    Value::Object(object([
                        ("command", Value::from(*command)),
                        ("description", Value::from(*description)),
                    ]))
                })
                .collect();
            let payload = object([("commands", Value::Array(commands))]);
            this.api().call("setMyCommands", payload, None).await?;
            // Initialized before returning, so that health is right at the boot report and a
            // bad token is refused here.
            if !this.0.bot.is_inited() {
                start(this.0.bot.init(None)).await?;
            }
            this.start_polling_with_recovery()
        }
    }

    /// Starts long polling, and starts it again when a conflict ends it.
    fn start_polling_with_recovery(&self) -> Result<(), AppError> {
        get_logger().map_err(|e| AppError::new(e.to_string()))?;
        self.0.state.borrow_mut().polling_alive = true;
        let weak = Rc::downgrade(&self.0);
        let started = start(self.0.bot.start(
            move |username| {
                let _ = log(
                    Level::Info,
                    format!("Telegram bot started: @{username}"),
                    [],
                );
                if let Some(inner) = weak.upgrade() {
                    inner.state.borrow_mut().retry_ms = 30_000.0;
                }
            },
            // What users sent while the daemon was restarting is kept.
            false,
        ));
        let this = self.clone();
        let _ = start(async move {
            let Err(error) = started.await else { return };
            this.0.state.borrow_mut().polling_alive = false;
            let message = AppError::from(error).message;
            let retryable = is_conflict(&message);
            let _ = log(
                Level::Error,
                "Telegram long-polling stopped with a fatal error",
                [
                    ("error", message.as_str().into()),
                    ("willRetry", retryable.into()),
                ],
            );
            if !retryable || this.0.state.borrow().disconnected {
                return;
            }
            let delay = {
                let mut state = this.0.state.borrow_mut();
                let delay = state.retry_ms;
                state.retry_ms = (delay * 2.0).min(300_000.0);
                delay
            };
            let again = this.clone();
            let timer = set_timeout(delay, move || {
                again.0.state.borrow_mut().retry_timer = None;
                let _ = again.start_polling_with_recovery();
            });
            timer.unref();
            this.0.state.borrow_mut().retry_timer = Some(timer);
        });
        Ok(())
    }

    fn close(&self) -> Result<(), AppError> {
        log(Level::Info, "Stopping Telegram bot...", [])?;
        let timer = {
            let mut state = self.0.state.borrow_mut();
            state.disconnected = true;
            state.polling_alive = false;
            state.retry_timer.take()
        };
        if let Some(timer) = timer {
            timer.clear();
        }
        // Not awaited: a failure here is an unhandled rejection.
        let stopped = self.0.bot.stop();
        detach("bot.stop", async move {
            stopped.await.map_err(|e| Thrown(AppError::from(e).message))
        });
        // Nobody answered them.
        let pending = std::mem::take(&mut self.0.state.borrow_mut().pending);
        for (_, pending) in pending {
            pending.settle(JsString::from(CONFIRMATION_NOT_ANSWERED));
        }
        self.0.state.borrow_mut().send_chains.clear();
        Ok(())
    }

    /// Polling liveness, not only that `init` once succeeded.
    pub fn healthy(&self) -> bool {
        self.0.bot.is_inited() && self.0.state.borrow().polling_alive
    }
}

/// `/\b409\b|conflict/i`.
fn is_conflict(message: &str) -> bool {
    let units: Vec<u16> = message.encode_utf16().collect();
    RegExp::from_str("\\b409\\b|conflict", "i").is_ok_and(|mut re| re.test(&units))
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for TelegramChannel {
    fn name(&self) -> String {
        "telegram".to_owned()
    }

    async fn connect(&self) -> Result<(), AppError> {
        self.open().await
    }

    async fn disconnect(&self) -> Result<(), AppError> {
        self.close()
    }

    fn is_healthy(&self) -> bool {
        self.healthy()
    }
}

impl IChannelReceiver for TelegramChannel {
    fn on_message(&self, handler: MessageHandler) {
        self.0.state.borrow_mut().handler = Some(handler);
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for TelegramChannel {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.send_plain(chat_id, text).await
    }

    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.send_formatted(chat_id, markdown, options).await
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelInteractive for TelegramChannel {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        self.ask(req).await
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelStreaming for TelegramChannel {
    async fn start_streaming_message(&self, chat_id: &str) -> Result<Option<String>, AppError> {
        Ok(self.stream_placeholder(chat_id).await)
    }

    async fn update_streaming_message(
        &self,
        chat_id: &str,
        stream_id: &str,
        accumulated_text: &JsString,
    ) -> Result<(), AppError> {
        self.preview(chat_id, stream_id, accumulated_text).await;
        Ok(())
    }

    async fn finalize_streaming_message(
        &self,
        chat_id: &str,
        stream_id: &str,
        final_text: &JsString,
    ) -> Result<(), AppError> {
        self.finalize(chat_id, stream_id, final_text).await
    }
}

impl Channel for TelegramChannel {
    fn streaming(&self) -> Option<&dyn IChannelStreaming> {
        Some(self)
    }
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

impl IChannelAdapter for TelegramChannel {
    fn claims_chat_id(&self, chat_id: &str) -> Option<bool> {
        Some(self.claims(chat_id))
    }

    fn set_feedback_handler(&self, port: Option<Rc<dyn ResponseFeedbackPort>>) {
        self.0.state.borrow_mut().feedback_port = port;
    }
}

impl HubMember for TelegramChannel {
    fn typing_indicator<'a>(&'a self, chat_id: &'a str) -> Optional<'a> {
        Some(Box::pin(self.send_typing(chat_id)))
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
