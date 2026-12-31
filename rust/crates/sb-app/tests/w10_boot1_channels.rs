//! `bootstrap-channels.test.ts`. The original mocks the channel classes and reads the arguments
//! they were built with; here the real channels are built over stand-ins for what they reach.
//! Its Teams case is left: this product has no Teams channel.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_boot1_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::bootstrap_channels::{
    ChannelHost, DashboardHost, initialize_channel, initialize_channel_hub, initialize_dashboard,
    initialize_rate_limiter,
};
use sb_channels::channels::cli::repl::ProcessSignals;
use sb_channels::channels::cli::stdio::StdTerminal;
use sb_channels::channels::discord::bot::DiscordDeps;
use sb_channels::channels::hub::hub_channel::{HubMember, OwnerStoreOption};
use sb_channels::channels::slack::app::SlackDeps;
use sb_channels::channels::slack::bolt::{
    ActionArgs, AppOptions, BoltApp, Call, CommandArgs, EventArgs, ListenOptions, Listener,
    MessageArgs, SlackError, WebApi,
};
use sb_channels::channels::telegram::channel::TelegramDeps;
use sb_channels::channels::telegram::client::{ApiError, BotApi};
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::channels::channel_core_interface::IChannelCore;
use sb_extensions::env::{EnvHost, ProcessEnv};
use sb_extensions::skills::World;
use sb_extensions::skills::skill_registry_client::{FetchResponse, RegistryFetch};
use sb_js::json::{Object, Value};
use sb_log::Level;
use sb_log::logger::create_logger;
use sb_log::runtime_paths::{Env, RuntimePaths};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_replay::TempDir;
use sb_rt::AbortSignal;
use sb_security::security::auth::{AuthManager, AuthOptions};
use sb_security::security::rate_limiter::RateLimitConfig;
use sb_values::common::constants::DEFAULT_RATE_LIMITS;
use sb_web::channels::web::channel::WebChannelDeps;
use sb_web::dashboard::server_types::Machine;
use w10_boot1_support::{Log, base_config, resolved};

struct NoSignals;

impl ProcessSignals for NoSignals {
    fn sigint_listener_count(&self) -> usize {
        0
    }
    fn emit_sigint(&self) {
        panic!("no case stops the process");
    }
    fn kill_self_with_sigint(&self) {
        panic!("no case stops the process");
    }
}

struct NoBot;

#[async_trait::async_trait(?Send)]
impl BotApi for NoBot {
    async fn call(
        &self,
        method: &str,
        _payload: Object,
        _signal: Option<AbortSignal>,
    ) -> Result<Value, ApiError> {
        panic!("building a channel calls no Telegram method, not {method}");
    }
}

/// What the Slack channel hands Bolt: `new App(…)` and `app.start(…)`.
#[derive(Default)]
struct Bolt {
    options: RefCell<Option<AppOptions>>,
    listen: RefCell<Option<Option<ListenOptions>>>,
}

struct App(Rc<Bolt>);

fn refused<T: Clone + 'static>() -> Call<T> {
    let task = Call::pending();
    task.settle(Err(SlackError::new("the test starts no receiver")));
    task
}

impl BoltApp for App {
    fn client(&self) -> Rc<dyn WebApi> {
        panic!("the app is not started");
    }
    fn message(&self, _listener: Listener<MessageArgs>) {}
    fn action(&self, _pattern: &str, _listener: Listener<ActionArgs>) {}
    fn event(&self, _name: &str, _listener: Listener<EventArgs>) {}
    fn command(&self, _name: &str, _listener: Listener<CommandArgs>) {}
    fn error(&self, _handler: Listener<SlackError>) {}
    fn start(&self, listen: Option<ListenOptions>) -> Call<()> {
        *self.0.listen.borrow_mut() = Some(listen);
        refused()
    }
    fn stop_receiver(&self) -> Option<Call<()>> {
        None
    }
}

/// The folder of one case, and the collaborators of its channels.
struct Suite {
    folder: TempDir,
    bolt: Rc<Bolt>,
    telegram_tokens: Rc<RefCell<Vec<String>>>,
}

impl Suite {
    fn new() -> Self {
        let folder = TempDir::new().unwrap();
        // The Telegram and Slack channels ask for the process's logger.
        static LOGS: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
        let logs = LOGS.get_or_init(|| TempDir::new().unwrap());
        create_logger("error", &format!("{}/log.txt", logs.path())).unwrap();
        Self {
            folder,
            bolt: Rc::default(),
            telegram_tokens: Rc::default(),
        }
    }

    /// `makeConfig()`.
    fn config(&self) -> Config {
        let mut config = base_config(&resolved(&self.folder));
        config.web.port = 3000.0;
        config.dashboard.enabled = false;
        config.dashboard.port = 9090.0;
        config.websocket_dashboard.auth_token = Some("secret".to_owned());
        config
    }

    fn host(&self) -> ChannelHost {
        let tokens = self.telegram_tokens.clone();
        let bolt = self.bolt.clone();
        let home = resolved(&self.folder);
        let env = Env::from([("SLACK_HTTP_PORT".to_owned(), "3200".to_owned())]);
        let owners = format!("{home}/hub-owners.db");
        ChannelHost {
            telegram: Rc::new(move |token| {
                tokens.borrow_mut().push(token.to_owned());
                Ok(TelegramDeps {
                    api: Rc::new(NoBot),
                    download: Rc::new(|_| Box::pin(async { Ok(None) })),
                    random_uuid: Rc::new(String::new),
                })
            }),
            // Nothing is sent before `connect`; a loopback address stands for `discord.com`.
            discord: DiscordDeps::process(Some("127.0.0.1:9".to_owned())),
            slack: Rc::new(move || {
                let bolt = bolt.clone();
                SlackDeps {
                    app: Rc::new(move |options| {
                        *bolt.options.borrow_mut() = Some(options);
                        Ok(Rc::new(App(bolt.clone())) as Rc<dyn BoltApp>)
                    }),
                    download: Rc::new(|_, _| panic!("no case downloads")),
                    random_uuid: Rc::new(String::new),
                    random: Rc::new(|| 0.5),
                    env: Rc::default(),
                }
            }),
            cli: Rc::new(|| (Rc::new(StdTerminal), Rc::new(NoSignals))),
            web: WebChannelDeps::new(
                sb_sqlite::Db::spawn().unwrap(),
                Env::new(),
                Vec::new(),
                format!("{home}/.strada"),
            ),
            env,
            hub_owners: Rc::new(move || {
                OwnerStoreOption::Given(Rc::new(
                    sb_channels::channels::hub::owner_store::HubOwnerStore::new(owners.clone()),
                ))
            }),
        }
    }

    /// The channel built for `kind`, and what `then` reads of it while the runtime runs.
    fn channel<T: Clone + 'static>(
        &self,
        kind: &'static str,
        config: Config,
        then: impl AsyncFnOnce(Rc<dyn HubMember>) -> T + 'static,
    ) -> Result<T, AppError> {
        let host = self.host();
        sb_rt::run(async move {
            let auth = Rc::new(AuthManager::new(&[], AuthOptions::default()));
            let channel = initialize_channel(kind, &config, &auth, &host).await?;
            Ok(then(channel).await)
        })
        .unwrap()
    }

    fn name(&self, kind: &'static str, config: Config) -> Result<String, AppError> {
        self.channel(kind, config, async |channel| channel.name())
    }

    fn error(&self, kind: &'static str, config: Config) -> AppError {
        self.name(kind, config).unwrap_err()
    }
}

#[test]
fn initialize_channel_should_return_a_cli_channel_for_cli() {
    let suite = Suite::new();
    assert_eq!(suite.name("cli", suite.config()).unwrap(), "cli");
}

#[test]
fn initialize_channel_should_return_a_web_channel_for_web() {
    let suite = Suite::new();
    assert_eq!(suite.name("web", suite.config()).unwrap(), "web");
}

#[test]
fn initialize_channel_boots_every_member_of_web_telegram_behind_one_hub_2026_09_09() {
    let suite = Suite::new();
    let mut config = suite.config();
    config.telegram.bot_token = Some("tg-token".to_owned());
    let host = suite.host();
    let (name, members) = sb_rt::run(async move {
        let auth = Rc::new(AuthManager::new(&[], AuthOptions::default()));
        let hub = initialize_channel_hub("web,telegram", &config, &auth, &host)
            .await
            .unwrap();
        let members: Vec<String> = hub.members().iter().map(|m| m.name()).collect();
        (hub.name(), members)
    })
    .unwrap();
    assert_eq!(name, "web+telegram");
    assert_eq!(members, ["web", "telegram"]);
    assert_eq!(*suite.telegram_tokens.borrow(), ["tg-token"]);
}

#[test]
fn initialize_channel_fails_the_whole_hub_when_one_member_cannot_be_built() {
    let suite = Suite::new();
    let error = suite.error("web,telegram", suite.config());
    assert_eq!(error.code.as_deref(), Some("MISSING_TELEGRAM_TOKEN"));
}

#[test]
fn initialize_channel_should_throw_missing_discord_token_when_discord_bot_token_is_missing() {
    let suite = Suite::new();
    let error = suite.error("discord", suite.config());
    assert_eq!(
        error.message,
        "DISCORD_BOT_TOKEN is required when using Discord channel"
    );
    assert_eq!(error.code.as_deref(), Some("MISSING_DISCORD_TOKEN"));
}

#[test]
fn initialize_channel_should_return_a_discord_channel_when_discord_bot_token_is_provided() {
    let suite = Suite::new();
    let mut config = suite.config();
    config.discord.bot_token = Some("abc123".to_owned());
    config.discord.guild_id = Some("guild1".to_owned());
    assert_eq!(suite.name("discord", config).unwrap(), "discord");
}

#[test]
fn initialize_channel_should_throw_missing_telegram_token_when_telegram_bot_token_is_missing() {
    let suite = Suite::new();
    let error = suite.error("telegram", suite.config());
    assert_eq!(
        error.message,
        "TELEGRAM_BOT_TOKEN is required when using Telegram channel"
    );
    assert_eq!(error.code.as_deref(), Some("MISSING_TELEGRAM_TOKEN"));
}

#[test]
fn initialize_channel_should_return_a_telegram_channel_when_telegram_bot_token_is_provided() {
    let suite = Suite::new();
    let mut config = suite.config();
    config.telegram.bot_token = Some("tg-token".to_owned());
    assert_eq!(suite.name("telegram", config).unwrap(), "telegram");
}

#[test]
fn initialize_channel_wires_slack_to_bind_host_s_address_and_slack_http_port() {
    let suite = Suite::new();
    let mut config = suite.config();
    config.bind_host = "0.0.0.0".to_owned();
    let token = ["xo", "xb-token"].concat();
    config.slack.bot_token = Some(token.clone());
    config.slack.signing_secret = Some("secret".to_owned());
    config.slack.socket_mode = false;
    let connected = suite
        .channel("slack", config, async |channel| channel.connect().await)
        .unwrap();
    assert!(connected.is_err());
    let options = suite.bolt.options.borrow().clone().unwrap();
    assert_eq!(options.token, token);
    assert!(!options.socket_mode);
    assert_eq!(options.port, Some(3200.0));
    assert_eq!(
        suite.bolt.listen.borrow().clone().unwrap(),
        Some(ListenOptions {
            port: 3200.0,
            host: "0.0.0.0".to_owned(),
        })
    );
}

#[test]
fn initialize_channel_should_default_to_telegram_channel_for_unknown_channel_type() {
    let suite = Suite::new();
    let mut config = suite.config();
    config.telegram.bot_token = Some("tg-token".to_owned());
    assert_eq!(suite.name("unknown-channel", config).unwrap(), "telegram");
}

// ─── initializeDashboard ────────────────────────────────────────────────────

struct NoRegistry;

impl RegistryFetch for NoRegistry {
    fn fetch(&self, url: &str, _: f64) -> sb_rt::Task<Result<FetchResponse, String>> {
        let message = format!("a test fetched {url}");
        sb_rt::start(async move { Err(message) })
    }
}

fn dashboard_host(home: &str) -> DashboardHost {
    let env = Env::from([
        ("HOME".to_owned(), home.to_owned()),
        ("PATH".to_owned(), format!("{home}/bin")),
    ]);
    let process = ProcessEnv::from_entries(env.clone().into_iter().collect());
    DashboardHost {
        runtime_paths: RuntimePaths {
            install_root: format!("{home}/install"),
            config_root: home.to_owned(),
            source_checkout: false,
        },
        env: Rc::new(env),
        machine: Rc::new(move || Machine {
            world: World {
                host: EnvHost::system(process.clone()),
                env: process.clone(),
                db: sb_sqlite::Db::spawn().unwrap(),
            },
            registry_fetch: Rc::new(NoRegistry),
        }),
    }
}

/// Whether a dashboard came of `config`; it is stopped again.
fn dashboard(suite: &Suite, config: Config, log: &Log) -> bool {
    let host = dashboard_host(&resolved(&suite.folder));
    let logger = log.logger;
    sb_rt::run(async move {
        let metrics = Rc::new(MetricsCollector::new());
        let server = initialize_dashboard(&config, metrics, None, &host, logger)
            .await
            .unwrap();
        if let Some(server) = &server {
            server.stop().await;
        }
        server.is_some()
    })
    .unwrap()
}

#[test]
fn initialize_dashboard_should_return_undefined_when_dashboard_is_disabled() {
    let suite = Suite::new();
    assert!(!dashboard(&suite, suite.config(), &Log::new()));
}

#[test]
fn initialize_dashboard_should_return_a_dashboard_server_when_dashboard_is_enabled() {
    let suite = Suite::new();
    let mut config = suite.config();
    config.dashboard.enabled = true;
    // Any free port.
    config.dashboard.port = 0.0;
    config.bind_host = "127.0.0.1".to_owned();
    assert!(dashboard(&suite, config, &Log::new()));
}

#[test]
fn initialize_dashboard_should_return_undefined_and_log_warn_when_dashboard_start_fails() {
    let suite = Suite::new();
    let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let mut config = suite.config();
    config.dashboard.enabled = true;
    config.dashboard.port = port.into();
    config.bind_host = "127.0.0.1".to_owned();
    let log = Log::new();
    assert!(!dashboard(&suite, config, &log));
    let warned = log.lines(Level::Warn, "Dashboard failed to start");
    assert_eq!(warned.len(), 1);
    // Node's own text for the port in use.
    assert_eq!(
        warned[0].get("error"),
        Some(&Value::from(format!(
            "listen EADDRINUSE: address already in use 127.0.0.1:{port}"
        )))
    );
}

// ─── initializeRateLimiter ──────────────────────────────────────────────────

/// The limiter's options, when one is built.
fn limits(set: impl FnOnce(&mut Config), log: &Log) -> Option<RateLimitConfig> {
    let suite = Suite::new();
    let mut config = suite.config();
    config.rate_limit.enabled = true;
    config.rate_limit.messages_per_minute = None;
    config.rate_limit.messages_per_hour = None;
    config.rate_limit.tokens_per_day = None;
    config.rate_limit.daily_budget_usd = None;
    config.rate_limit.monthly_budget_usd = None;
    set(&mut config);
    initialize_rate_limiter(&config, log.logger)
        .unwrap()
        .map(|limiter| limiter.get_config())
}

fn all(config: &mut Config) {
    config.rate_limit.messages_per_minute = Some(10.0);
    config.rate_limit.messages_per_hour = Some(100.0);
    config.rate_limit.tokens_per_day = Some(50_000.0);
    config.rate_limit.daily_budget_usd = Some(5.0);
    config.rate_limit.monthly_budget_usd = Some(50.0);
}

#[test]
fn initialize_rate_limiter_should_return_undefined_when_rate_limiting_is_disabled() {
    let built = limits(|config| config.rate_limit.enabled = false, &Log::new());
    assert_eq!(built, None);
}

#[test]
fn initialize_rate_limiter_should_return_a_rate_limiter_when_rate_limiting_is_enabled() {
    assert!(limits(all, &Log::new()).is_some());
}

#[test]
fn initialize_rate_limiter_should_log_rate_limiter_initialization_details() {
    let log = Log::new();
    limits(all, &log);
    let logged = log.lines(Level::Info, "Rate limiter initialized");
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].get("messagesPerMinute"), Some(&Value::from(10.0)));
    assert_eq!(logged[0].get("dailyBudgetUsd"), Some(&Value::from(5.0)));
}

#[test]
fn initialize_rate_limiter_an_unset_limit_takes_the_built_in_default() {
    assert_eq!(
        limits(|_| {}, &Log::new()),
        Some(RateLimitConfig {
            messages_per_minute: DEFAULT_RATE_LIMITS.messages_per_minute,
            messages_per_hour: DEFAULT_RATE_LIMITS.messages_per_hour,
            tokens_per_day: DEFAULT_RATE_LIMITS.tokens_per_day,
            daily_budget_usd: DEFAULT_RATE_LIMITS.daily_budget_usd,
            monthly_budget_usd: DEFAULT_RATE_LIMITS.monthly_budget_usd,
        })
    );
}

#[test]
fn initialize_rate_limiter_an_explicit_0_stays_0_unlimited_instead_of_becoming_the_default() {
    let built = limits(
        |config| {
            config.rate_limit.messages_per_minute = Some(0.0);
            config.rate_limit.messages_per_hour = Some(0.0);
            config.rate_limit.tokens_per_day = Some(0.0);
            config.rate_limit.daily_budget_usd = Some(0.0);
            config.rate_limit.monthly_budget_usd = Some(0.0);
        },
        &Log::new(),
    );
    assert_eq!(
        built,
        Some(RateLimitConfig {
            messages_per_minute: 0.0,
            messages_per_hour: 0.0,
            tokens_per_day: 0.0,
            daily_budget_usd: 0.0,
            monthly_budget_usd: 0.0,
        })
    );
}

#[test]
fn initialize_rate_limiter_an_unset_limit_next_to_an_explicit_one_each_keeps_its_own_meaning() {
    let built = limits(
        |config| {
            config.rate_limit.daily_budget_usd = Some(0.0);
            config.rate_limit.tokens_per_day = Some(42.0);
        },
        &Log::new(),
    )
    .unwrap();
    assert_eq!(built.daily_budget_usd, 0.0);
    assert_eq!(built.tokens_per_day, 42.0);
    assert_eq!(
        built.monthly_budget_usd,
        DEFAULT_RATE_LIMITS.monthly_budget_usd
    );
}
