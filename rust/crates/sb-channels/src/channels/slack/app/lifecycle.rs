//! Construction, connect, disconnect, the health check and the channel traits.

use std::cell::RefCell;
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
use sb_log::secret_sanitizer::sanitize_error;
use sb_log::{Level, Meta, get_logger};
use sb_net::common::env_proxy::{EnvProxyAgent, env_proxy_agent};
use sb_net::net::{SocketTransport, TlsTrust};
use sb_net::utils::media_processor::{DownloadedMedia, MediaNet, download_media};
use sb_rt::{TimerHandle, date_now, set_interval, start};

use super::chat_id::is_slack_chat_id;
use super::config::{DEFAULT_SLACK_HTTP_PORT, SlackConfig};
use super::confirmations::{CONFIRMATION_TIMEOUT_MS, Pending};
use super::outbound::QueuedMessage;
use super::streaming::StreamingMessage;
use crate::channels::hub::hub_channel::{HubMember, Optional};
use crate::channels::message_queue::{MessageQueue, math_random};
use crate::channels::slack::bolt::app::{Environment, app_factory};
use crate::channels::slack::bolt::{
    AppFactory, AppOptions, BoltApp, ListenOptions, SlackError, WebApi, member,
};
use crate::channels::slack::commands::{
    RouteMessage, SlashCommandAuthConfig, register_slash_commands,
};
use crate::channels::slack::rate_limiter::{
    CustomTiers, SlackRateLimiter, StreamingRateLimiter, TierOverride,
};

const QUEUE_PROCESS_INTERVAL_MS: f64 = 50.0;
const HEALTH_INTERVAL_MS: f64 = 30000.0;

/// `downloadMedia(url, { headers })`.
pub type Download = Rc<
    dyn Fn(
        String,
        Vec<(String, String)>,
    ) -> LocalFuture<'static, Result<Option<DownloadedMedia>, AppError>>,
>;

/// What the channel reaches that is not its own.
#[derive(Clone)]
pub struct SlackDeps {
    /// `new App(…)`.
    pub app: AppFactory,
    pub download: Download,
    /// `crypto.randomUUID`.
    pub random_uuid: Rc<dyn Fn() -> String>,
    /// `Math.random`.
    pub random: Rc<dyn Fn() -> f64>,
    /// `process.env`.
    pub env: Rc<std::collections::HashMap<String, String>>,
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

/// `downloadMedia` over the network.
fn process_download() -> Download {
    let net = MediaNet {
        transport: Rc::new(SocketTransport::new(TlsTrust::default())),
        resolver: None,
    };
    Rc::new(move |url, headers| {
        let net = net.clone();
        Box::pin(async move {
            start(download_media(net, url, Some(headers)))
                .await
                .map_err(|e| AppError::new(e.to_string()))
        })
    })
}

impl SlackDeps {
    /// What the process reaches.
    pub fn process() -> Self {
        let random: Rc<dyn Fn() -> f64> = Rc::new(math_random);
        Self {
            app: app_factory(Environment::process(random.clone())),
            download: process_download(),
            random_uuid: Rc::new(random_uuid),
            random,
            env: Rc::new(
                std::env::vars_os()
                    .map(|(name, value)| {
                        let text = |s: std::ffi::OsString| s.to_string_lossy().into_owned();
                        (text(name), text(value))
                    })
                    .collect(),
            ),
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    pub app: Option<Rc<dyn BoltApp>>,
    pub handler: Option<MessageHandler>,
    pub feedback_port: Option<Rc<dyn ResponseFeedbackPort>>,
    pub pending: LinkedHashMap<String, Pending>,
    pub streaming: LinkedHashMap<String, StreamingMessage>,
    pub seen_reactions: LinkedHashMap<String, ()>,
    pub bot_user_id: Option<String>,
    queue_interval: Option<TimerHandle>,
    health_interval: Option<TimerHandle>,
    connected: bool,
    proxy_agent: Option<EnvProxyAgent>,
}

pub(super) struct Inner {
    pub config: SlackConfig,
    pub deps: SlackDeps,
    pub rate_limiter: SlackRateLimiter,
    pub streaming_limiter: Rc<StreamingRateLimiter>,
    pub file_upload_limiter: SlackRateLimiter,
    pub queue: MessageQueue<QueuedMessage, ()>,
    /// What the send now under way threw: the queue asks it for `statusCode` and `retryAfter`,
    /// which its error type does not hold.
    pub last_send_error: RefCell<Option<SlackError>>,
    pub state: RefCell<State>,
}

/// A handle: clones are the same channel.
#[derive(Clone)]
pub struct SlackChannel(pub(super) Rc<Inner>);

/// `getLogger().<level>(message, meta)`.
pub(super) fn log(level: Level, message: &str, meta: Meta) {
    if let Some(logger) = sb_log::logger() {
        let empty = meta.iter().next().is_none();
        let meta = (!empty).then_some(meta);
        // A log call never fails its caller.
        let _ = logger.log(level, message, meta);
    }
}

/// `sanitizeError(error)`.
pub(super) fn sanitized(message: &str) -> Value {
    sanitize_error(message).map_or_else(|error| Value::from(error.to_string()), Value::from)
}

/// `{ error: sanitizeError(error) }`, with what follows it.
pub(super) fn error_meta<const N: usize>(message: &str, rest: [(&str, Value); N]) -> Meta {
    let mut meta = Meta::new();
    meta.insert("error", sanitized(message));
    for (key, value) in rest {
        if value != Value::Undefined {
            meta.insert(key, value);
        }
    }
    meta
}

pub(super) fn not_initialized() -> AppError {
    AppError::new("Slack client not initialized")
}

impl SlackChannel {
    /// `new SlackChannel(config)`; it asks for the logger.
    pub fn new(config: SlackConfig, deps: SlackDeps) -> Result<Self, AppError> {
        get_logger().map_err(|e| AppError::new(e.to_string()))?;
        let rate_limiter = SlackRateLimiter::new(CustomTiers::default(), deps.random.clone());
        let streaming_limiter = Rc::new(StreamingRateLimiter::new(2.0));
        let file_upload_limiter = SlackRateLimiter::new(
            CustomTiers {
                tier1: Some(TierOverride {
                    requests_per_minute: Some(10.0),
                    burst_allowance: Some(2.0),
                    requests_per_hour: None,
                }),
                ..CustomTiers::default()
            },
            deps.random.clone(),
        );
        Ok(Self(Rc::new_cyclic(|weak| Inner {
            queue: Self::make_queue(weak.clone(), deps.random.clone()),
            config,
            deps,
            rate_limiter,
            streaming_limiter,
            file_upload_limiter,
            last_send_error: RefCell::default(),
            state: RefCell::default(),
        })))
    }

    pub(super) fn app(&self) -> Option<Rc<dyn BoltApp>> {
        self.0.state.borrow().app.clone()
    }

    /// `this.app.client`, where `this.app?.client` was just seen to be there.
    pub(super) fn client(&self) -> Result<Rc<dyn WebApi>, AppError> {
        self.app()
            .map(|app| app.client())
            .ok_or_else(not_initialized)
    }

    /// `this.app!.client` after an `await`, when `disconnect()` may have run.
    pub(super) fn client_now(&self) -> Result<Rc<dyn WebApi>, SlackError> {
        self.app()
            .map(|app| app.client())
            .ok_or_else(|| SlackError::new("Cannot read properties of null (reading 'client')"))
    }

    async fn connect_steps(&self) -> Result<(), AppError> {
        let config = &self.0.config;
        let env = self.0.deps.env.clone();
        let socket_mode = config.socket_mode.unwrap_or(true);
        // Socket mode binds no HTTP port.
        let listen = if socket_mode {
            None
        } else {
            let host = match &config.host {
                Some(host) => host.clone(),
                None => sb_config::config::bind_host::resolve_bind_host(&env)
                    .map_err(|e| AppError::new(e.to_string()))?,
            };
            Some(ListenOptions {
                port: config.port.unwrap_or(DEFAULT_SLACK_HTTP_PORT),
                host,
            })
        };
        let agent = env_proxy_agent(&|name: &str| env.get(name).cloned());
        self.0.state.borrow_mut().proxy_agent.clone_from(&agent);
        let app = (self.0.deps.app)(AppOptions {
            token: config.bot_token.clone(),
            signing_secret: config.signing_secret.clone(),
            app_token: config.app_token.clone(),
            socket_mode,
            port: listen.as_ref().map(|l| l.port),
            agent,
        })?;
        self.0.state.borrow_mut().app = Some(app.clone());

        self.register_event_handlers(&*app);
        let this = self.clone();
        let route: RouteMessage = Rc::new(move |msg| {
            let this = this.clone();
            Box::pin(async move {
                let handler = this.0.state.borrow().handler.clone();
                if let Some(handler) = handler {
                    start(handler(msg)).await?;
                }
                Ok(())
            })
        });
        register_slash_commands(
            &*app,
            &SlashCommandAuthConfig {
                allowed_workspaces: config.allowed_workspaces.clone(),
                allowed_user_ids: config.allowed_user_ids.clone(),
            },
            Some(route),
        );

        app.start(listen).await?;

        self.0.state.borrow_mut().connected = true;
        let meta: Meta = [("socketMode", Value::from(socket_mode))]
            .into_iter()
            .collect();
        log(Level::Info, "Slack channel connected", meta);

        start(self.clone().refresh_bot_user_id()).await;
        self.start_queue_processor();
        self.start_health_check();
        Ok(())
    }

    async fn open(&self) -> Result<(), AppError> {
        let done = self.connect_steps().await;
        if let Err(error) = &done {
            log(
                Level::Error,
                "Failed to connect to Slack",
                error_meta(&error.message, []),
            );
        }
        done
    }

    async fn close(&self) -> Result<(), AppError> {
        let (intervals, pending) = {
            let mut state = self.0.state.borrow_mut();
            state.connected = false;
            let intervals = [state.queue_interval.take(), state.health_interval.take()];
            (intervals, std::mem::take(&mut state.pending))
        };
        for interval in intervals.into_iter().flatten() {
            interval.clear();
        }
        // Each timer goes with its prompt, which is rejected.
        for (_, pending) in pending {
            if let Some(timeout) = &pending.timeout {
                timeout.clear();
            }
            pending
                .answer
                .settle(Err(AppError::new("Channel disconnected")));
        }
        // A queued message's promise settles only while the queue runs.
        self.0.queue.reject_all("Channel disconnected");

        if let Some(app) = self.app() {
            if let Some(stopped) = app.stop_receiver() {
                stopped.await?;
            }
            self.0.state.borrow_mut().app = None;
        }
        self.0.state.borrow_mut().proxy_agent = None;

        log(Level::Info, "Slack channel disconnected", Meta::new());
        Ok(())
    }

    async fn refresh_bot_user_id(self) {
        let Some(app) = self.app() else { return };
        let result = app.client().call("auth.test", Value::Undefined).await;
        let id = result.ok().and_then(|result| {
            member(&result, "user_id")
                .as_str()
                .filter(|id| !id.is_empty())
                .map(JsString::to_string_lossy)
        });
        self.0.state.borrow_mut().bot_user_id = id;
    }

    fn start_queue_processor(&self) {
        let this = self.clone();
        let interval = set_interval(QUEUE_PROCESS_INTERVAL_MS, move || {
            let _ = start(this.0.queue.process_queue());
        });
        self.0.state.borrow_mut().queue_interval = Some(interval);
    }

    fn start_health_check(&self) {
        let this = self.clone();
        let interval = set_interval(HEALTH_INTERVAL_MS, move || {
            let _ = start(this.clone().health_check());
        });
        self.0.state.borrow_mut().health_interval = Some(interval);
    }

    /// Keeps probing while unhealthy, so that one blip does not last for the life of the process.
    async fn health_check(self) {
        if let Some(app) = self.app() {
            let probe = app.client().call("auth.test", Value::Undefined);
            match probe.await {
                Ok(_) => {
                    let mut state = self.0.state.borrow_mut();
                    // A probe still in flight when `disconnect()` ran does not revive it.
                    if state.health_interval.is_some() {
                        state.connected = true;
                    }
                }
                Err(error) => {
                    log(
                        Level::Error,
                        "Health check failed",
                        error_meta(&error.message, []),
                    );
                    self.0.state.borrow_mut().connected = false;
                }
            }
        }

        // Old pending confirmations.
        let now = date_now();
        let old: Vec<Pending> = {
            let mut state = self.0.state.borrow_mut();
            let keys: Vec<String> = state
                .pending
                .iter()
                .filter(|(_, p)| now - p.timestamp > CONFIRMATION_TIMEOUT_MS)
                .map(|(key, _)| key.clone())
                .collect();
            keys.iter()
                .filter_map(|key| state.pending.remove(key))
                .collect()
        };
        for pending in old {
            if let Some(timeout) = &pending.timeout {
                timeout.clear();
            }
            pending.answer.settle(Ok(JsString::from("timeout")));
        }
    }

    pub fn healthy(&self) -> bool {
        let state = self.0.state.borrow();
        state.connected && state.app.is_some()
    }

    /// Whether a chat id has Slack's shape.
    pub fn claims(&self, chat_id: &str) -> bool {
        is_slack_chat_id(chat_id)
    }

    /// What the queue holds, as the original's tests read it.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn message_queue(&self) -> &MessageQueue<QueuedMessage, ()> {
        &self.0.queue
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelCore for SlackChannel {
    fn name(&self) -> String {
        "slack".to_owned()
    }

    async fn connect(&self) -> Result<(), AppError> {
        self.open().await
    }

    async fn disconnect(&self) -> Result<(), AppError> {
        self.close().await
    }

    fn is_healthy(&self) -> bool {
        self.healthy()
    }
}

impl IChannelReceiver for SlackChannel {
    fn on_message(&self, handler: MessageHandler) {
        self.0.state.borrow_mut().handler = Some(handler);
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for SlackChannel {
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
impl IChannelInteractive for SlackChannel {
    async fn request_confirmation(&self, req: ConfirmationRequest) -> Result<JsString, AppError> {
        self.ask(req).await
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelStreaming for SlackChannel {
    async fn start_streaming_message(&self, chat_id: &str) -> Result<Option<String>, AppError> {
        self.stream_placeholder(chat_id).await.map(Some)
    }

    async fn update_streaming_message(
        &self,
        _chat_id: &str,
        stream_id: &str,
        accumulated_text: &JsString,
    ) -> Result<(), AppError> {
        self.stream_preview(stream_id, accumulated_text).await;
        Ok(())
    }

    async fn finalize_streaming_message(
        &self,
        _chat_id: &str,
        stream_id: &str,
        final_text: &JsString,
    ) -> Result<(), AppError> {
        self.stream_finish(stream_id, final_text).await;
        Ok(())
    }
}

impl Channel for SlackChannel {
    fn streaming(&self) -> Option<&dyn IChannelStreaming> {
        Some(self)
    }
    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        Some(self)
    }
}

impl IChannelAdapter for SlackChannel {
    fn claims_chat_id(&self, chat_id: &str) -> Option<bool> {
        Some(self.claims(chat_id))
    }

    fn set_feedback_handler(&self, port: Option<Rc<dyn ResponseFeedbackPort>>) {
        self.0.state.borrow_mut().feedback_port = port;
    }
}

impl HubMember for SlackChannel {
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
