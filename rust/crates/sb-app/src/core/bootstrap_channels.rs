//! Channel setup, dashboard initialization and rate limiter creation
//! (`core/bootstrap-channels.ts`).

use std::rc::Rc;

use sb_channels::channels::cli::repl::{CliChannel, ProcessSignals, Terminal};
use sb_channels::channels::discord::bot::{DiscordChannel, DiscordDeps, DiscordOptions};
use sb_channels::channels::discord::commands::get_default_slash_commands;
use sb_channels::channels::hub::hub_channel::{HubChannel, HubMember, OwnerStoreOption};
use sb_channels::channels::slack::app::{
    SlackChannel, SlackConfig, SlackDeps, resolve_slack_http_port,
};
use sb_channels::channels::telegram::channel::{TelegramChannel, TelegramDeps, TelegramRateLimit};
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::memory::manager::MemoryStats;
use sb_contracts::memory::memory_interface::IMemoryManager;
use sb_instance::core::operator_credential::operator_credential_path;
use sb_js::json::{Object, Value};
use sb_log::runtime_paths::{Env, RuntimePaths};
use sb_log::{Meta, logger::Logger};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_security::security::auth::AuthManager;
use sb_security::security::host_validation::resolve_allowed_hosts;
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};
use sb_values::channels::channel_spec::parse_channel_spec;
use sb_values::common::constants::DEFAULT_RATE_LIMITS;
use sb_web::channels::web::channel::{WebChannel, WebChannelDeps, WebChannelOptions};
use sb_web::dashboard::server::{DashboardServer, DashboardServerOptions};
use sb_web::dashboard::server_types::Machine;

use super::app_error::app_error;

/// A token's Telegram collaborators.
pub type TelegramFactory = Rc<dyn Fn(&str) -> Result<TelegramDeps, AppError>>;
/// The terminal and the process of the CLI channel.
pub type CliFactory = Rc<dyn Fn() -> (Rc<dyn Terminal>, Rc<dyn ProcessSignals>)>;

/// What the channels reach that is not their own.
pub struct ChannelHost {
    pub telegram: TelegramFactory,
    pub discord: DiscordDeps,
    pub slack: Rc<dyn Fn() -> SlackDeps>,
    pub cli: CliFactory,
    pub web: WebChannelDeps,
    /// `process.env`, for `SLACK_HTTP_PORT`.
    pub env: Env,
    /// Where a hub of several channels keeps who owns which chat. The product passes
    /// `OwnerStoreOption::Default`, the file in the Strada home.
    pub hub_owners: Rc<dyn Fn() -> OwnerStoreOption>,
}

fn text(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

/// `initializeChannel`. With several members (`web,telegram`) every one boots, and a hub
/// routes each chat to the member it arrived on.
#[allow(clippy::type_complexity)]
pub fn initialize_channel<'a>(
    channel_type: &'a str,
    config: &'a Config,
    auth: &'a Rc<AuthManager>,
    host: &'a ChannelHost,
) -> std::pin::Pin<Box<dyn Future<Output = Result<Rc<dyn HubMember>, AppError>> + 'a>> {
    Box::pin(async move {
        let members = parse_channel_spec(Some(channel_type));
        if members.len() > 1 {
            let kinds = members.iter().map(|m| m.as_str());
            let hub = build_hub(kinds, config, auth, host).await?;
            return Ok(Rc::new(hub) as Rc<dyn HubMember>);
        }
        build_channel(channel_type, config, auth, host)
    })
}

/// One hub over a channel of each kind.
async fn build_hub<'a>(
    kinds: impl Iterator<Item = &'a str>,
    config: &Config,
    auth: &Rc<AuthManager>,
    host: &ChannelHost,
) -> Result<HubChannel, AppError> {
    let mut adapters = Vec::new();
    for kind in kinds {
        adapters.push(initialize_channel(kind, config, auth, host).await?);
    }
    HubChannel::new(adapters, (host.hub_owners)())
}

/// [`initialize_channel`] of a spec with several members, as the hub itself, so that a test can
/// read its members.
#[cfg(any(test, feature = "test-hooks"))]
pub async fn initialize_channel_hub(
    channel_type: &str,
    config: &Config,
    auth: &Rc<AuthManager>,
    host: &ChannelHost,
) -> Result<HubChannel, AppError> {
    let members = parse_channel_spec(Some(channel_type));
    build_hub(members.iter().map(|m| m.as_str()), config, auth, host).await
}

fn build_channel(
    channel_type: &str,
    config: &Config,
    auth: &Rc<AuthManager>,
    host: &ChannelHost,
) -> Result<Rc<dyn HubMember>, AppError> {
    Ok(match channel_type {
        "cli" => {
            let (terminal, process) = (host.cli)();
            Rc::new(CliChannel::new(terminal, process))
        }
        "discord" => {
            let Some(token) = text(&config.discord.bot_token) else {
                return Err(app_error(
                    "DISCORD_BOT_TOKEN is required when using Discord channel",
                    "MISSING_DISCORD_TOKEN",
                ));
            };
            Rc::new(DiscordChannel::new(
                token,
                (**auth).clone(),
                DiscordOptions {
                    guild_id: config.discord.guild_id.clone(),
                    slash_commands: get_default_slash_commands(),
                },
                host.discord.clone(),
            ))
        }
        "web" => Rc::new(
            WebChannel::new(
                config.web.port,
                config.dashboard.port,
                WebChannelOptions {
                    dashboard_auth_token: config.websocket_dashboard.auth_token.clone(),
                    bind_host: Some(config.bind_host.clone()),
                    identity_db_path: Some(sb_js::path::join(&[
                        &config.memory.db_path,
                        "web-identities.db",
                    ])),
                    // Attachment links must still resolve after a restart.
                    attachment_db_path: Some(sb_js::path::join(&[
                        &config.memory.db_path,
                        "web-attachments.db",
                    ])),
                    trusted_origins: None,
                    allowed_hosts: None,
                },
                host.web.clone(),
            )
            .map_err(|e| AppError::new(e.to_string()))?,
        ),
        "slack" => {
            let Some(token) = text(&config.slack.bot_token) else {
                return Err(app_error(
                    "SLACK_BOT_TOKEN is required for Slack channel",
                    "MISSING_SLACK_CONFIG",
                ));
            };
            // HTTP-receiver mode binds like every other listener.
            let port = resolve_slack_http_port(host.env.get("SLACK_HTTP_PORT").map(String::as_str))
                .map_err(|e| AppError::new(e.to_string()))?;
            Rc::new(SlackChannel::new(
                SlackConfig {
                    bot_token: token.to_owned(),
                    signing_secret: config.slack.signing_secret.clone().unwrap_or_default(),
                    app_token: config.slack.app_token.clone(),
                    socket_mode: Some(config.slack.socket_mode),
                    port: Some(port),
                    host: Some(config.bind_host.clone()),
                    allowed_workspaces: config.slack.allowed_workspaces.clone(),
                    allowed_user_ids: config.slack.allowed_user_ids.clone(),
                },
                (host.slack)(),
            )?)
        }
        "teams" => {
            if text(&config.teams.app_id).is_none() || text(&config.teams.app_password).is_none() {
                return Err(app_error(
                    "TEAMS_APP_ID and TEAMS_APP_PASSWORD are required for Teams channel",
                    "MISSING_TEAMS_CONFIG",
                ));
            }
            return Err(app_error(
                "The Teams channel is not available in this build of Strada.Brain",
                "TEAMS_UNSUPPORTED",
            ));
        }
        // `telegram`, and every unknown type.
        _ => {
            let Some(token) = text(&config.telegram.bot_token) else {
                return Err(app_error(
                    "TELEGRAM_BOT_TOKEN is required when using Telegram channel",
                    "MISSING_TELEGRAM_TOKEN",
                ));
            };
            Rc::new(TelegramChannel::new(
                token,
                auth.clone(),
                TelegramRateLimit::default(),
                (host.telegram)(token)?,
            )?)
        }
    })
}

/// What the dashboard server reaches that is not its own.
pub struct DashboardHost {
    pub runtime_paths: RuntimePaths,
    pub env: Rc<Env>,
    pub machine: Rc<dyn Fn() -> Machine>,
}

/// The `MemoryStats` object, members in the order the interface declares them.
pub(crate) fn memory_stats_value(stats: &MemoryStats) -> Value {
    let mut out = Object::new();
    out.insert("totalEntries", stats.total_entries);
    out.insert(
        "entriesByType",
        Value::Object(stats.entries_by_type.clone()),
    );
    out.insert(
        "entriesByImportance",
        Value::Object(stats.entries_by_importance.clone()),
    );
    out.insert("conversationCount", stats.conversation_count);
    out.insert("noteCount", stats.note_count);
    out.insert("errorCount", stats.error_count);
    out.insert("archivedCount", stats.archived_count);
    out.insert("hasAnalysisCache", stats.has_analysis_cache);
    out.insert("storageSizeBytes", stats.storage_size_bytes);
    if let Some(at) = stats.last_compacted_at {
        out.insert("lastCompactedAt", at);
    }
    out.insert("averageQueryTimeMs", stats.average_query_time_ms);
    Value::Object(out)
}

pub async fn initialize_dashboard(
    config: &Config,
    metrics: Rc<MetricsCollector>,
    memory_manager: Option<Rc<dyn IMemoryManager>>,
    host: &DashboardHost,
    logger: &'static Logger,
) -> Result<Option<Rc<DashboardServer>>, AppError> {
    if !config.dashboard.enabled {
        return Ok(None);
    }
    let env = host.env.clone();
    let allowed_hosts = resolve_allowed_hosts(|name| env.get(name).cloned());
    let dashboard = Rc::new(
        DashboardServer::new(DashboardServerOptions {
            port: config.dashboard.port as u16,
            metrics,
            get_memory_stats: Rc::new(move || {
                let stats = memory_manager.as_ref()?.get_stats().ok()?;
                Some((stats.total_entries, stats.has_analysis_cache))
            }),
            // The portal proxies browser mutations here and forwards their `Origin`, so its
            // port is the one foreign loopback port the same-origin gate may trust.
            trusted_browser_ports: vec![config.web.port],
            bind_host: Some(config.bind_host.clone()),
            allowed_hosts: Some(allowed_hosts),
            // The credential `strada daemon …` in a shell uses, next to the runtime lock.
            operator_credential_file: Some(operator_credential_path(
                &host.runtime_paths.config_root,
                &host.runtime_paths.install_root,
            )),
            // Here, not with the daemon context: `start` serves `/api` at once.
            dashboard_token: config.websocket_dashboard.auth_token.clone(),
            env: host.env.clone(),
            machine: (host.machine)(),
        })
        .map_err(|e| AppError::new(e.to_string()))?,
    );
    let started = dashboard.clone();
    match sb_rt::start(async move { started.start().await.map_err(|e| e.to_string()) }).await {
        Ok(()) => Ok(Some(dashboard)),
        Err(error) => {
            let meta: Meta = [("error", Value::from(error.as_str()))]
                .into_iter()
                .collect();
            let _ = logger.warn("Dashboard failed to start", Some(meta));
            Ok(None)
        }
    }
}

pub fn initialize_rate_limiter(
    config: &Config,
    logger: &'static Logger,
) -> Result<Option<Rc<RateLimiter>>, AppError> {
    if !config.rate_limit.enabled {
        return Ok(None);
    }
    // `??`, not `||`: an explicit 0 is "unlimited" and must survive.
    let limits = &config.rate_limit;
    let messages_per_minute = limits
        .messages_per_minute
        .unwrap_or(DEFAULT_RATE_LIMITS.messages_per_minute);
    let daily_budget_usd = limits
        .daily_budget_usd
        .unwrap_or(DEFAULT_RATE_LIMITS.daily_budget_usd);
    let limiter = RateLimiter::new(
        RateLimitOptions {
            messages_per_minute: Some(messages_per_minute),
            messages_per_hour: Some(
                limits
                    .messages_per_hour
                    .unwrap_or(DEFAULT_RATE_LIMITS.messages_per_hour),
            ),
            tokens_per_day: Some(
                limits
                    .tokens_per_day
                    .unwrap_or(DEFAULT_RATE_LIMITS.tokens_per_day),
            ),
            daily_budget_usd: Some(daily_budget_usd),
            monthly_budget_usd: Some(
                limits
                    .monthly_budget_usd
                    .unwrap_or(DEFAULT_RATE_LIMITS.monthly_budget_usd),
            ),
        },
        None,
    )
    .map_err(|e| AppError::new(e.to_string()))?;
    let meta: Meta = [
        ("messagesPerMinute", Value::from(messages_per_minute)),
        ("dailyBudgetUsd", Value::from(daily_budget_usd)),
    ]
    .into_iter()
    .collect();
    let _ = logger.info("Rate limiter initialized", Some(meta));
    Ok(Some(Rc::new(limiter)))
}
