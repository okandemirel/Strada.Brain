//! `src/index.ts`, lines 497-805: `startApp`, the setup hand-off and the setup flow.

use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_instance::core::daemon_mode::should_enable_daemon_mode;
use sb_instance::core::runtime_lifecycle::{
    describe_unsignalled_lock_holder, get_matching_local_runtime_processes,
    infer_channel_from_runtime_command, is_tcp_port_busy,
};
use sb_instance::core::runtime_lock::{
    AcquireOptions, AcquireResult, LockPayload, Release, STALE_AFTER_MS, acquire_runtime_lock,
};
use sb_js::json::Value;
use sb_js::number;
use sb_log::logger::{Logger, Meta, create_logger};
use sb_log::runtime_paths::{self, RuntimePathOptions};
use sb_net::common::env_proxy::report_env_proxy;
use sb_rt::{Task, start};
use sb_values::channels::channel_spec::parse_channel_spec;
use sb_values::common::constants::SupportedChannelType;

use super::process::{
    is_valid_channel_type, read_this_install_runtime_lock_holder, supported_types,
};
use super::update::create_cli_auto_updater;
use super::{Cli, Leave, modules};
use crate::core::auto_updater::AutoUpdateConfig;
use crate::core::bootstrap::BootstrapOptions;
use crate::core::setup_wizard::{
    SetupWizard, SetupWizardOptions, WizardDeps, build_setup_access_url, build_setup_ready_url,
};
use crate::core::shutdown_handlers::{
    Failure, ShutdownHandlerOptions, ShutdownStep, StdConsole, setup_shutdown_handlers,
};
use crate::core::terminal_wizard::{SetupMethod, TerminalWizardDeps, run_terminal_wizard};
use crate::environment;

const MAX_WIZARD_ATTEMPTS: u32 = 3;

/// `error instanceof AppError`: the names of `common/errors.ts`'s classes.
const APP_ERRORS: [&str; 24] = [
    "AppError",
    "ValidationError",
    "SecurityError",
    "UnauthorizedError",
    "ForbiddenError",
    "RateLimitError",
    "ConfigError",
    "MissingConfigError",
    "ToolExecutionError",
    "ToolNotFoundError",
    "ProviderError",
    "ProviderTimeoutError",
    "ChannelError",
    "MemoryError",
    "StorageError",
    "RAGError",
    "EmbeddingError",
    "VectorStoreError",
    "NotFoundError",
    "FileNotFoundError",
    "FileSystemError",
    "PathValidationError",
    "NetworkError",
    "TimeoutError",
];

/// What `startApp` keeps of the application `bootstrap` built.
#[derive(Clone)]
pub struct Running {
    pub shutdown: ShutdownStep,
}

/// `bootstrap(options)`. A test passes its own.
pub type Boot = Rc<dyn Fn(Rc<Cli>, BootstrapOptions) -> Task<Result<Running, AppError>>>;

/// How the `try` of `startApp` ends other than by returning.
enum Failed {
    /// `process.exit`, which no `catch` sees.
    Exit(i32),
    Error(AppError),
}

fn thrown(message: impl std::fmt::Display) -> Failed {
    Failed::Error(AppError::new(message.to_string()))
}

/// `Number.parseInt(process.env["SETUP_WIZARD_PORT"] ?? "3000", 10) || 3000`.
fn wizard_port(cli: &Cli) -> f64 {
    let env = cli.env.borrow();
    let text = env.get("SETUP_WIZARD_PORT").map_or("3000", String::as_str);
    let port = number::parse_int(text, 10);
    if port == 0.0 || port.is_nan() {
        3000.0
    } else {
        port
    }
}

fn wizard(cli: &Cli, port: f64) -> Result<SetupWizard, Leave> {
    let listenable = (0.0..=65_535.0).contains(&port);
    if !listenable {
        return Err(Leave::Thrown(format!(
            "options.port should be >= 0 and < 65536. Received type number ({}).",
            number::number_to_string(port)
        )));
    }
    Ok(SetupWizard::new(
        SetupWizardOptions {
            port: Some(port as u16),
            allowed_hosts: None,
        },
        WizardDeps::process(cli.env(), cli.module_dir.clone()),
    ))
}

/// `buildSetupAccessUrl(port)`, which takes any number, one no server can listen on too.
fn access_url(port: f64) -> String {
    let port = format!(":{}/", number::number_to_string(port));
    build_setup_access_url(0, None).replacen(":0/", &port, 1)
}

/// Reloads `.env` into `process.env` and resets the config cache.
fn reload_env(cli: &Cli, wizard: &SetupWizard) -> Result<(), Leave> {
    let removed = wizard.get_removed_env_keys();
    let mut env = cli.env.borrow_mut();
    let file = runtime_paths::resolve_dotenv_path(&RuntimePathOptions {
        module_dir: Some(cli.module_dir.clone()),
        env: Some(env.clone()),
        ..RuntimePathOptions::default()
    });
    environment::reload(&mut env, &file, &removed).map_err(Leave::thrown)?;
    // It serves on until the app has started, and reads `process.env` at each request.
    wizard.set_env(env.clone());
    sb_config::config::config::reset_config_cache();
    Ok(())
}

fn load(cli: &Cli) -> Result<Rc<sb_config::config::config_types::Config>, String> {
    sb_config::config::config::load_config(Some(&cli.env())).map_err(|e| e.to_string())
}

type Started = Pin<Box<dyn Future<Output = Result<(), Leave>>>>;

/// `startApp(channelType, daemonMode, initialWizard)`.
pub fn start_app(
    cli: Rc<Cli>,
    channel: String,
    daemon_mode: bool,
    initial: Option<SetupWizard>,
) -> Started {
    Box::pin(run(cli, channel, daemon_mode, initial))
}

async fn run(
    cli: Rc<Cli>,
    channel: String,
    daemon_mode: bool,
    initial: Option<SetupWizard>,
) -> Result<(), Leave> {
    let port = wizard_port(&cli);
    let mut active = initial;

    if let Some(wizard) = &active {
        reload_env(&cli, wizard)?;
    }

    // Try loading config; if invalid and using the web channel, launch the setup wizard.
    let mut config = load(&cli);
    if let Err(error) = &config {
        if let Some(wizard) = active.clone() {
            wizard.mark_bootstrap_failed(&format!(
                "Configuration was saved, but validation still failed: {error}"
            ));
            return start(retry_after_next_setup_save(
                cli,
                wizard,
                channel,
                daemon_mode,
            ))
            .await;
        }

        if channel == "web" {
            for attempt in 1..=MAX_WIZARD_ATTEMPTS {
                cli.log(&if attempt == 1 {
                    "Configuration missing or invalid. Starting setup wizard...".to_owned()
                } else {
                    format!(
                        "Configuration still invalid. Retrying setup wizard (attempt {attempt}/{MAX_WIZARD_ATTEMPTS})..."
                    )
                });
                cli.log(&format!(
                    "Open {} in your browser to configure.",
                    access_url(port)
                ));
                let wizard = wizard(&cli, port)?;
                let started = wizard.clone();
                start(async move { started.start().await })
                    .await
                    .map_err(|e| Leave::Thrown(e.0))?;
                cli.log("Setup complete! Validating configuration...");
                reload_env(&cli, &wizard)?;
                config = load(&cli);
                match &config {
                    Ok(_) => {
                        // Keep the wizard alive until the app starts on the same port.
                        active = Some(wizard);
                        break;
                    }
                    Err(error) => {
                        let closing = wizard.clone();
                        start(async move { closing.shutdown().await }).await;
                        cli.error(&format!("Configuration invalid: {error}"));
                    }
                }
            }
            if let Err(error) = &config {
                cli.error(&format!(
                    "Configuration still invalid after {MAX_WIZARD_ATTEMPTS} attempts: {error}"
                ));
                return Err(Leave::Exit(1));
            }
        } else {
            // Non-web channels: offer the setup wizard as a web-based option.
            cli.error(&format!(
                "Config invalid: {error}. Run 'strada setup' to configure."
            ));
            cli.log(&format!(
                "\nStarting setup wizard on {} \u{2014} open in your browser to configure.",
                access_url(port)
            ));
            let wizard = wizard(&cli, port)?;
            let started = wizard.clone();
            start(async move { started.start().await })
                .await
                .map_err(|e| Leave::Thrown(e.0))?;
            cli.log("Setup complete! Validating configuration...");
            let closing = wizard.clone();
            start(async move { closing.shutdown().await }).await;
            reload_env(&cli, &wizard)?;
            config = load(&cli);
            if let Err(error) = &config {
                cli.error(&format!("Configuration still invalid: {error}"));
                return Err(Leave::Exit(1));
            }
        }
    }

    let config = config.map_err(Leave::Thrown)?;
    let logger =
        create_logger(config.log_level.as_str(), &config.log_file).map_err(Leave::thrown)?;
    log_paths(&cli, logger, port)?;
    report_env_proxy(&cli.env_proxy, logger);

    let wants_web = parse_channel_spec(Some(&channel)).contains(&SupportedChannelType::Web);
    if wants_web && active.is_none() && start(already_running(cli.clone(), config.clone())).await? {
        return Ok(());
    }

    let mut lock: Option<Release> = None;
    let started = start_in_try(
        &cli,
        &channel,
        daemon_mode,
        &config,
        logger,
        &mut active,
        &mut lock,
    )
    .await;
    let error = match started {
        Ok(never) => match never {},
        Err(Failed::Exit(code)) => return Err(Leave::Exit(code)),
        Err(Failed::Error(error)) => error,
    };

    if let Some(wizard) = &active {
        let detail = error.message.clone();
        // Best-effort re-open so the failure state can still be surfaced.
        let reopened = wizard.clone();
        let _ = start(async move { reopened.listen().await }).await;
        wizard.mark_bootstrap_failed(&detail);
        let mut meta = Meta::new();
        meta.insert("detail", detail.as_str());
        meta.insert("channelType", channel.as_str());
        logger
            .error("Setup bootstrap handoff failed", Some(meta))
            .map_err(Leave::thrown)?;
    }
    let mut meta = Meta::new();
    if APP_ERRORS.contains(&error.name.as_str()) {
        if let Some(code) = &error.code {
            meta.insert("code", code.as_str());
        }
        meta.insert("message", error.message.as_str());
        logger
            .error("Failed to start application", Some(meta))
            .map_err(Leave::thrown)?;
    } else {
        meta.insert("error", error.message.as_str());
        meta.insert(
            "stack",
            stack(&error.name, &error.message, "startApp").as_str(),
        );
        logger
            .error("Unexpected error during startup", Some(meta))
            .map_err(Leave::thrown)?;
    }
    // A failed start must not keep the install locked.
    if let Some(lock) = lock {
        let _ = lock.release().await;
    }
    if let Some(wizard) = active {
        return start(retry_after_next_setup_save(
            cli,
            wizard,
            channel,
            daemon_mode,
        ))
        .await;
    }
    Err(Leave::Exit(1))
}

/// `error.stack` as it begins, and the place it was caught: the frames of the original are
/// JavaScript's and cannot be had here.
pub(super) fn stack(name: &str, message: &str, place: &str) -> String {
    // `Error.prototype.toString` leaves the colon out of an empty message.
    let colon = if message.is_empty() { "" } else { ": " };
    format!("{name}{colon}{message}\n    at {place}")
}

fn log_paths(cli: &Cli, logger: &Logger, port: f64) -> Result<(), Leave> {
    let mut meta = Meta::new();
    meta.insert("installRoot", cli.paths.install_root.as_str());
    meta.insert("configRoot", cli.paths.config_root.as_str());
    meta.insert("cwd", modules::current_dir().as_str());
    meta.insert("sourceCheckout", Value::Bool(cli.paths.source_checkout));
    meta.insert("setupWizardPort", Value::Number(port));
    logger
        .info("Runtime paths resolved", Some(meta))
        .map_err(Leave::thrown)
}

/// The check before a web start: `true` when this install's web runtime is already up, and an
/// exit when something else holds its ports.
async fn already_running(
    cli: Rc<Cli>,
    config: Rc<sb_config::config::config_types::Config>,
) -> Result<bool, Leave> {
    let updater = start(create_cli_auto_updater(
        cli.clone(),
        Some(AutoUpdateConfig::from(&config.auto_update)),
    ))
    .await?;
    let inspection = updater
        .inspect_local_runtimes()
        .await
        .map_err(Leave::thrown)?;
    let holder = start({
        let cli = cli.clone();
        async move { read_this_install_runtime_lock_holder(&cli).await }
    })
    .await;
    let matching = get_matching_local_runtime_processes(
        &inspection,
        Some(f64::from(std::process::id())),
        holder.as_ref(),
    );
    let default_channel = cli.default_channel();
    let channel_of = |command: &str| infer_channel_from_runtime_command(command, &default_channel);
    let web: Vec<_> = matching
        .iter()
        .filter(|runtime| {
            parse_channel_spec(Some(&channel_of(&runtime.command)))
                .contains(&SupportedChannelType::Web)
        })
        .collect();
    let mut busy = Vec::new();
    for port in [config.web.port, config.dashboard.port] {
        if start(is_tcp_port_busy(port, None))
            .await
            .map_err(|e| Leave::Thrown(e.message))?
        {
            busy.push(number::number_to_string(port));
        }
    }

    if let Some(active) = web.first()
        && !busy.is_empty()
    {
        cli.log(&format!(
            "Strada is already running from this install (PID {}, channel {}).",
            number::number_to_string(active.pid),
            channel_of(&active.command)
        ));
        cli.log(&format!(
            "Web: http://127.0.0.1:{}",
            number::number_to_string(config.web.port)
        ));
        cli.log(&format!(
            "Dashboard: http://127.0.0.1:{}",
            number::number_to_string(config.dashboard.port)
        ));
        cli.log("Use `strada restart` to restart it or `strada kill` to stop it.");
        return Ok(true);
    }

    if web.is_empty() && !busy.is_empty() {
        // A start of the same moment may be the cause: one start's probe of a port can make
        // the other's find it busy, and the winner takes the lock before its ports.
        if holder.is_none() {
            let mut still_busy = false;
            for port in [config.web.port, config.dashboard.port] {
                still_busy |= start(is_tcp_port_busy(port, None))
                    .await
                    .map_err(|e| Leave::Thrown(e.message))?;
            }
            let now = start({
                let cli = cli.clone();
                async move { read_this_install_runtime_lock_holder(&cli).await }
            })
            .await;
            if let Some(now) = now.filter(|h| h.holder.pid != f64::from(std::process::id())) {
                start(say_already_running(cli.clone(), now.holder, now.local)).await;
                return Err(Leave::Exit(1));
            }
            // Free again, so nothing holds it: on to the lock, which says who has the install.
            if !still_busy {
                return Ok(false);
            }
        }
        let hint = inspection
            .runtimes
            .first()
            .map_or_else(String::new, |found| {
                format!(
                    " Detected local runtime PID {} from {}.",
                    number::number_to_string(found.pid),
                    found
                        .cwd
                        .as_deref()
                        .unwrap_or("an unknown working directory")
                )
            });
        let several = busy.len() > 1;
        cli.error(&format!(
            "Cannot start web mode because port{} {} {} already in use.{hint}",
            if several { "s" } else { "" },
            busy.join(", "),
            if several { "are" } else { "is" }
        ));
        cli.error("Stop the conflicting process or use a different configured port.");
        return Err(Leave::Exit(1));
    }
    Ok(false)
}

/// The refusal of a start whose install another runtime holds.
async fn say_already_running(cli: Rc<Cli>, holder: LockPayload, local: bool) {
    let pid = number::number_to_string(holder.pid);
    let elsewhere = if local {
        String::new()
    } else {
        format!(
            " on {}, in another container or host",
            holder
                .host
                .as_ref()
                .map_or_else(|| "another host".to_owned(), |h| h.to_string_lossy())
        )
    };
    let or = |text: String, other: &str| {
        if text.is_empty() {
            other.to_owned()
        } else {
            text
        }
    };
    cli.error(&format!(
        "Strada is already running for this install (PID {pid}{elsewhere}, channel {}, started {}).",
        or(holder.channel.to_string_lossy(), "unknown"),
        or(holder.started_at_iso.to_string_lossy(), "at an unknown time")
    ));
    // kill and restart leave a holder alone that they cannot confirm as the runtime.
    let unsignalled = if local {
        let cli = cli.clone();
        let holder = start(async move { read_this_install_runtime_lock_holder(&cli).await }).await;
        describe_unsignalled_lock_holder(holder.as_ref(), Some(f64::from(std::process::id())))
    } else {
        None
    };
    match unsignalled {
        Some(lines) => lines.iter().for_each(|line| cli.error(line)),
        None if local => cli.error(
            "Use `strada restart` to replace it or `strada kill` to stop it first.",
        ),
        None => cli.error(&format!(
            "Stop it where it runs. If it crashed, its lock is taken over once it has gone {}s without a refresh.",
            number::number_to_string(number::round(STALE_AFTER_MS / 1000.0))
        )),
    }
}

/// The `try` block: it ends only in an exit or an error, for a started app is kept until the
/// process leaves.
async fn start_in_try(
    cli: &Rc<Cli>,
    channel: &str,
    daemon_mode: bool,
    config: &Rc<sb_config::config::config_types::Config>,
    logger: &'static Logger,
    active: &mut Option<SetupWizard>,
    lock: &mut Option<Release>,
) -> Result<std::convert::Infallible, Failed> {
    if !is_valid_channel_type(channel) {
        let mut error = AppError::new(format!(
            "Invalid channel type: {channel}. Supported: {}",
            supported_types()
        ));
        error.name = "AppError".to_owned();
        error.code = Some("INVALID_CHANNEL_TYPE".to_owned());
        return Err(Failed::Error(error));
    }

    if let Some(wizard) = active {
        wizard.mark_bootstrap_starting(Some("Strada is starting the main web app."));
        let mut meta = Meta::new();
        meta.insert("channelType", channel);
        meta.insert("webPort", Value::Number(config.web.port));
        meta.insert("dashboardPort", Value::Number(config.dashboard.port));
        logger
            .info("Setup bootstrap handoff started", Some(meta))
            .map_err(thrown)?;
    }
    let post_setup_bootstrap = active
        .as_ref()
        .and_then(SetupWizard::get_pending_post_setup_bootstrap);

    // Single-instance gate, before bootstrap touches the SQLite stores.
    let acquired = start(acquire_runtime_lock(AcquireOptions {
        install_root: cli.paths.install_root.clone(),
        // The install root may be read-only; the config root is always writable.
        config_root: cli.paths.config_root.clone(),
        channel_type: channel.to_owned(),
        logger: Some(logger),
        pauses: None,
    }))
    .await
    .map_err(thrown)?;
    let release = match acquired {
        AcquireResult::Acquired(release) => release,
        AcquireResult::Refused {
            holder,
            local,
            recovery_file,
        } => {
            let pid = number::number_to_string(holder.pid);
            let host = holder
                .host
                .as_ref()
                .map(|h| h.to_string_lossy())
                .filter(|h| !h.is_empty());
            if let Some(file) = recovery_file.filter(|f| !f.is_empty()) {
                let on = host.map_or_else(String::new, |h| format!(" on {h}"));
                cli.error(&format!(
                    "Another start (PID {pid}{on}) is taking over this install's stale runtime lock and has not finished ({file})."
                ));
                cli.error(&format!(
                    "If no other Strada start is running, delete {file} and start again."
                ));
                return Err(Failed::Exit(1));
            }
            start(say_already_running(cli.clone(), holder, local)).await;
            return Err(Failed::Exit(1));
        }
    };
    *lock = Some(release.clone());

    let env = cli.env();
    let daemon = should_enable_daemon_mode(channel, daemon_mode, &|name| env.get(name).cloned());
    // `await import("./core/bootstrap.js")`.
    sb_rt::yield_now().await;
    let before = active.clone().map(|wizard| {
        Box::new(move || {
            Box::pin(async move {
                start(async move { wizard.shutdown().await }).await;
                Ok(())
            }) as sb_contracts::LocalFuture<'static, Result<(), AppError>>
        }) as crate::core::bootstrap_stages::stage_finalization::BeforeConnect
    });
    let options = BootstrapOptions {
        channel_type: channel.to_owned(),
        config: config.clone(),
        daemon_mode: daemon,
        before_channel_connect: before,
        post_setup_bootstrap,
    };
    let app = (cli.boot)(cli.clone(), options)
        .await
        .map_err(Failed::Error)?;

    if let Some(wizard) = active.take() {
        // When the wizard ran on another port than the web channel, a relative redirect would
        // point the browser back at the closed wizard port.
        let ready = build_setup_ready_url(config.web.port as u16);
        wizard.mark_bootstrap_ready(Some(&ready), None);
        let mut meta = Meta::new();
        meta.insert("readyUrl", ready.as_str());
        meta.insert("channelType", channel);
        logger
            .info("Setup bootstrap handoff ready", Some(meta))
            .map_err(thrown)?;
    }

    // Release the runtime lock after the app drains.
    let after: ShutdownStep = Rc::new(move || {
        let released = release.release();
        start(async move {
            released.await.map_err(|e| Failure::Error {
                message: e.to_string(),
                stack: None,
            })
        })
    });
    setup_shutdown_handlers(ShutdownHandlerOptions {
        shutdown: app.shutdown,
        after_shutdown: Some(after),
        proc: cli.process.clone(),
        log: None,
        out: Rc::new(StdConsole),
    });
    cli.armed.set(false);

    // The process stays until a shutdown handler ends it.
    match Task::<std::convert::Infallible>::pending().await {}
}

/// A failed start after setup keeps the wizard up; the next Save starts the app again.
async fn retry_after_next_setup_save(
    cli: Rc<Cli>,
    wizard: SetupWizard,
    channel: String,
    daemon_mode: bool,
) -> Result<(), Leave> {
    let waiting = wizard.clone();
    start(async move { waiting.wait_for_completion().await }).await;
    start(start_app(cli, channel, daemon_mode, Some(wizard))).await
}

async fn start_web_app_from_setup_wizard(
    cli: Rc<Cli>,
    wizard: Option<SetupWizard>,
) -> Result<(), Leave> {
    let Some(wizard) = wizard else {
        return Ok(());
    };
    start(start_app(cli, "web".to_owned(), false, Some(wizard))).await
}

/// `runSetupFlow(mode)`.
pub async fn run_setup_flow(cli: Rc<Cli>, mode: Option<SetupMethod>) -> Result<(), Leave> {
    // `await import("./core/terminal-wizard.js")`.
    sb_rt::yield_now().await;
    let module_dir = cli.module_dir.clone();
    let env = cli.env();
    let wizard = start(async move {
        let deps = TerminalWizardDeps::process(env, module_dir);
        // The catch reads the message alone.
        run_terminal_wizard(mode, &deps)
            .await
            .map_err(Leave::thrown)
    })
    .await?;
    start(start_web_app_from_setup_wizard(cli, wizard)).await
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_empty_message_leaves_no_colon() {
        assert_eq!(super::stack("Error", "", "p"), "Error\n    at p");
        assert_eq!(super::stack("Error", "m", "p"), "Error: m\n    at p");
    }
}
