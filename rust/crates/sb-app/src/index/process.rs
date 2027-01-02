//! `src/index.ts`, lines 895-1093: the runtime lock, `status`, `kill`, `restart`, `supervise`
//! and the channel names.

use std::path::Path;
use std::rc::Rc;

use sb_contracts::core::auto_updater::RuntimeProcessInfo;
use sb_instance::core::runtime_lifecycle::{
    DEFAULT_STOP_TIMEOUT_MS, StopRuntimeProcessesOptions, describe_unsignalled_lock_holder,
    get_matching_local_runtime_processes, infer_channel_from_runtime_command, is_tcp_port_busy,
    restart_needs_web_ports, stop_runtime_processes, wait_for_port_free,
};
use sb_instance::core::runtime_lock::{RuntimeLockHolder, read_runtime_lock_holder};
use sb_js::{Regex, number, path};
use sb_log::logger::create_logger;
use sb_log::runtime_paths::Env;
use sb_rt::start;
use sb_values::channels::channel_spec::is_valid_channel_spec;
use sb_values::common::constants::CHANNEL_DEFAULTS;

use super::update::create_cli_auto_updater;
use super::{Cli, Leave};
use crate::core::launcher::get_launch_default_channel;
use crate::core::status_report::{GatherOptions, gather_status_report, render_status_report};

/// `isValidChannelType`: a single type or a comma list, every member of which must exist.
pub fn is_valid_channel_type(channel: &str) -> bool {
    is_valid_channel_spec(Some(channel))
}

/// `CHANNEL_DEFAULTS.SUPPORTED_TYPES.join(", ")`.
pub fn supported_types() -> String {
    CHANNEL_DEFAULTS
        .supported_types
        .iter()
        .map(|t| t.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// `warnIfWindows`.
fn warn_if_windows(cli: &Cli) -> bool {
    if cfg!(windows) {
        cli.error(
            "Runtime detection is not supported on Windows. Process management commands (kill, restart, status) are unavailable.",
        );
        return true;
    }
    false
}

/// This install's runtime as its lock names it, read the way `start` acquires it.
pub async fn read_this_install_runtime_lock_holder(cli: &Cli) -> Option<RuntimeLockHolder> {
    start(read_runtime_lock_holder(
        cli.paths.install_root.clone(),
        cli.paths.config_root.clone(),
    ))
    .await
}

fn own_pid() -> f64 {
    f64::from(std::process::id())
}

/// A lock holder kill and restart will not signal still holds this install: say who and what
/// to do, and fail.
fn report_unsignalled_lock_holder(
    cli: &Cli,
    holder: Option<&RuntimeLockHolder>,
) -> Result<(), Leave> {
    let Some(lines) = describe_unsignalled_lock_holder(holder, Some(own_pid())) else {
        return Ok(());
    };
    for line in lines {
        cli.error(&line);
    }
    Err(Leave::Exit(1))
}

fn cwd_or(runtime: &RuntimeProcessInfo, unknown: &str) -> String {
    runtime.cwd.clone().unwrap_or_else(|| unknown.to_owned())
}

pub async fn run_status_command(cli: Rc<Cli>) -> Result<(), Leave> {
    if warn_if_windows(&cli) {
        return Ok(());
    }
    let updater = start(create_cli_auto_updater(cli.clone(), None)).await?;
    let inspection = updater
        .inspect_local_runtimes()
        .await
        .map_err(Leave::thrown)?;
    let lock_holder = start({
        let cli = cli.clone();
        async move { read_this_install_runtime_lock_holder(&cli).await }
    })
    .await;
    let matching =
        get_matching_local_runtime_processes(&inspection, Some(own_pid()), lock_holder.as_ref());

    cli.log(&format!("Install root: {}", inspection.install_root));
    cli.log(&format!("Version: v{}", updater.get_current_version()));
    cli.log(&format!(
        "Install method: {}",
        updater.detect_install_method().as_str()
    ));

    let env = cli.env();
    let config = sb_config::config::config::load_config(Some(&env));
    if let Ok(config) = &config {
        let web = start(is_tcp_port_busy(config.web.port, None))
            .await
            .map_err(|e| Leave::Thrown(e.message))?;
        let dashboard = start(is_tcp_port_busy(config.dashboard.port, None))
            .await
            .map_err(|e| Leave::Thrown(e.message))?;
        let state = |busy| if busy { "busy" } else { "free" };
        cli.log(&format!(
            "Web port {}: {}",
            number::number_to_string(config.web.port),
            state(web)
        ));
        cli.log(&format!(
            "Dashboard port {}: {}",
            number::number_to_string(config.dashboard.port),
            state(dashboard)
        ));
    }

    if matching.is_empty() {
        let lines = describe_unsignalled_lock_holder(lock_holder.as_ref(), Some(own_pid()))
            .map_or_else(
                || vec!["no active process detected for this install.".to_owned()],
                |lines| lines.to_vec(),
            );
        for (at, line) in lines.iter().enumerate() {
            cli.log(&if at == 0 {
                format!("Runtime: {line}")
            } else {
                format!("  {line}")
            });
        }
    } else {
        cli.log(&format!(
            "Runtime: {} active process{} for this install.",
            matching.len(),
            if matching.len() == 1 { "" } else { "es" }
        ));
        for runtime in &matching {
            let channel =
                infer_channel_from_runtime_command(&runtime.command, &cli.default_channel());
            cli.log(&format!(
                "- PID {} ({channel}) from {}",
                number::number_to_string(runtime.pid),
                cwd_or(runtime, "unknown working directory")
            ));
        }
    }

    let foreign: Vec<&RuntimeProcessInfo> = inspection
        .runtimes
        .iter()
        .filter(|runtime| {
            runtime.cwd.as_ref().is_none_or(|cwd| {
                path::resolve(&[cwd], super::modules::current_dir) != inspection.install_root
            }) && !matching.iter().any(|m| m.pid == runtime.pid)
        })
        .collect();
    if !foreign.is_empty() {
        cli.log("Other local Strada runtimes:");
        for runtime in foreign {
            cli.log(&format!(
                "- PID {} from {}",
                number::number_to_string(runtime.pid),
                cwd_or(runtime, "unknown working directory")
            ));
        }
    }

    // Operator read-out: health, provider benches, campaign, last auto-update.
    match config {
        Ok(config) => {
            // `await import("./core/status-report.js")`.
            sb_rt::yield_now().await;
            let options = GatherOptions {
                memory_db_path: config.memory.db_path.clone(),
                install_root: inspection.install_root.clone(),
                update_records_root: Some(updater.get_update_records_root()),
                health_url: Some(format!(
                    "http://127.0.0.1:{}/health",
                    number::number_to_string(config.web.port)
                )),
                now: None,
                fetch: None,
                load_campaigns: None,
            };
            let report = start(async move { gather_status_report(&options).await }).await;
            for line in render_status_report(&report).map_err(Leave::thrown)? {
                cli.log(&line.to_string_lossy());
            }
        }
        Err(_) => cli
            .log("Config not loadable — health, providers, campaign and update history not read."),
    }
    Ok(())
}

/// A graceful stop can take a minute; say so, or people Ctrl-C it into a hard kill.
fn announce_graceful_stop(cli: &Cli, force: bool) {
    if force {
        return;
    }
    cli.log(&format!(
        "Waiting up to {}s for a graceful shutdown (--force stops immediately)...",
        number::number_to_string(number::round(DEFAULT_STOP_TIMEOUT_MS / 1000.0))
    ));
}

fn stop_options(force: bool) -> StopRuntimeProcessesOptions {
    StopRuntimeProcessesOptions {
        force,
        ..StopRuntimeProcessesOptions::default()
    }
}

pub async fn run_kill_command(cli: Rc<Cli>, force: bool) -> Result<(), Leave> {
    if warn_if_windows(&cli) {
        return Ok(());
    }
    let updater = start(create_cli_auto_updater(cli.clone(), None)).await?;
    let inspection = updater
        .inspect_local_runtimes()
        .await
        .map_err(Leave::thrown)?;
    let lock_holder = start({
        let cli = cli.clone();
        async move { read_this_install_runtime_lock_holder(&cli).await }
    })
    .await;
    let matching =
        get_matching_local_runtime_processes(&inspection, Some(own_pid()), lock_holder.as_ref());

    if matching.is_empty() {
        report_unsignalled_lock_holder(&cli, lock_holder.as_ref())?;
        cli.log(&format!(
            "No running Strada runtime detected for {}.",
            inspection.install_root
        ));
        return Ok(());
    }

    announce_graceful_stop(&cli, force);
    let result = start(stop_runtime_processes(matching, stop_options(force))).await;
    for runtime in &result.stopped {
        cli.log(&format!(
            "Stopped PID {}.",
            number::number_to_string(runtime.pid)
        ));
    }
    for runtime in &result.already_stopped {
        cli.log(&format!(
            "PID {} was already stopped.",
            number::number_to_string(runtime.pid)
        ));
    }
    report_failed(&cli, &result.failed)
}

fn report_failed(cli: &Cli, failed: &[RuntimeProcessInfo]) -> Result<(), Leave> {
    if failed.is_empty() {
        return Ok(());
    }
    for runtime in failed {
        cli.error(&format!(
            "Failed to stop PID {}.",
            number::number_to_string(runtime.pid)
        ));
    }
    Err(Leave::Exit(1))
}

fn matches(pattern: &str, text: &str) -> bool {
    // Both patterns are fixed and compile.
    Regex::new(pattern, "")
        .ok()
        .is_some_and(|mut re| re.test(text).unwrap_or(false))
}

pub async fn run_restart_command(
    cli: Rc<Cli>,
    channel: Option<String>,
    daemon_mode: Option<bool>,
    force: bool,
) -> Result<(), Leave> {
    if warn_if_windows(&cli) {
        return Ok(());
    }
    let updater = start(create_cli_auto_updater(cli.clone(), None)).await?;
    let inspection = updater
        .inspect_local_runtimes()
        .await
        .map_err(Leave::thrown)?;
    let lock_holder = start({
        let cli = cli.clone();
        async move { read_this_install_runtime_lock_holder(&cli).await }
    })
    .await;
    let matching =
        get_matching_local_runtime_processes(&inspection, Some(own_pid()), lock_holder.as_ref());
    let default_channel = if channel.as_deref().is_none_or(str::is_empty) {
        get_launch_default_channel(&cli.env()).map_err(Leave::thrown)?
    } else {
        cli.default_channel()
    };
    let inferred = matching.first().map_or_else(
        || default_channel.clone(),
        |first| infer_channel_from_runtime_command(&first.command, &default_channel),
    );
    let next = channel.unwrap_or(inferred);

    if !is_valid_channel_type(&next) {
        cli.error(&format!(
            "Invalid channel type: {next}. Supported: {}",
            supported_types()
        ));
        return Err(Leave::Exit(1));
    }

    if matching.is_empty() {
        report_unsignalled_lock_holder(&cli, lock_holder.as_ref())?;
        cli.log("No running local Strada runtime detected; starting a fresh process.");
    } else {
        cli.log(&format!(
            "Restarting {} local runtime process{}...",
            matching.len(),
            if matching.len() == 1 { "" } else { "es" }
        ));
        announce_graceful_stop(&cli, force);
        let result = start(stop_runtime_processes(
            matching.clone(),
            stop_options(force),
        ))
        .await;
        report_failed(&cli, &result.failed)?;

        // Wait for ports to become free after stopping old process (TIME_WAIT).
        if restart_needs_web_ports(&next) {
            let env = cli.env();
            if let Ok(config) = sb_config::config::config::load_config(Some(&env)) {
                let web = start(wait_for_port_free(config.web.port, None, None));
                let dashboard = start(wait_for_port_free(config.dashboard.port, None, None));
                let free = sb_rt::all(vec![web, dashboard]).await;
                if free.contains(&false) {
                    cli.error("Warning: ports may still be occupied. Proceeding with restart...");
                }
            }
        }
    }

    let was_supervised = matching
        .iter()
        .any(|runtime| matches(r"\bsupervise\b", &runtime.command));
    if was_supervised && daemon_mode.is_none() {
        cli.log(
            "Previous process was running under `strada supervise`. Restarting in supervisor mode.",
        );
        create_configured_logger(&cli)?
            .info("Restarting in supervisor mode after restart command", None)
            .map_err(Leave::thrown)?;
        return start(run_daemon(cli, next)).await;
    }

    let inferred_daemon = matching
        .iter()
        .any(|runtime| matches(r"\s--daemon(?:\s|$)", &runtime.command));
    let daemon = daemon_mode == Some(true) || inferred_daemon;
    start(super::start::start_app(cli, next, daemon, None)).await
}

/// `loadConfig()` and `createLogger(...)`.
fn create_configured_logger(cli: &Cli) -> Result<&'static sb_log::logger::Logger, Leave> {
    let env = cli.env();
    let config = sb_config::config::config::load_config(Some(&env)).map_err(Leave::thrown)?;
    create_logger(config.log_level.as_str(), &config.log_file).map_err(Leave::thrown)
}

/// The action of `supervise`.
pub async fn supervise(cli: Rc<Cli>, channel: String) -> Result<(), Leave> {
    let logger = create_configured_logger(&cli)?;
    logger
        .info("Starting Strada Brain in supervisor mode", None)
        .map_err(Leave::thrown)?;
    start(run_daemon(cli, channel)).await
}

/// Set on the supervisor's child, which takes it off again: the Node version was asked.
pub(super) const NODE_ASKED: &str = "STRADA_NATIVE_NODE_ASKED";

/// The supervisor's process. Where the package installed this program, every child is the program
/// of the version installed then: an update under a running supervisor installs a new one beside it.
#[cfg(unix)]
struct Relaunch {
    inner: crate::gateway::daemon::SystemProcess,
    root: String,
    /// Asked at the start: an update of the npm package moves the running program away.
    installed: bool,
    node: String,
}

#[cfg(unix)]
impl crate::gateway::daemon::DaemonProcess for Relaunch {
    fn env(&self) -> Env {
        self.inner.env()
    }

    fn platform(&self) -> String {
        self.inner.platform()
    }

    fn fork(
        &self,
        entry_point: &str,
        args: &[String],
        env: Env,
        listener: crate::gateway::daemon::DaemonListener,
    ) -> Rc<dyn crate::gateway::daemon::DaemonChild> {
        let (program, mut all) =
            crate::native::child_program(&self.root, entry_point, self.installed, &self.node);
        all.extend_from_slice(args);
        let mut env = env;
        env.insert(NODE_ASKED.to_owned(), "1".to_owned());
        self.inner.fork(&program, &all, env, listener)
    }

    fn on_signal(&self, signal: &'static str, handler: Rc<dyn Fn()>) {
        self.inner.on_signal(signal, handler);
    }

    fn set_exit_code(&self, code: i32) {
        self.inner.set_exit_code(code);
    }

    fn exit(&self, code: i32) {
        self.inner.exit(code);
    }
}

/// `new Daemon({ args: ["start", "--channel", channel] })` and `await daemon.start()`, and then
/// what keeps the original's process alive.
#[cfg(unix)]
async fn run_daemon(cli: Rc<Cli>, channel: String) -> Result<(), Leave> {
    use crate::core::boot_report::supervisor_death_marker_path;
    use crate::gateway::daemon::{Daemon, DaemonOptions, DaemonSurroundings, SystemProcess};

    let program = std::env::current_exe()
        .map_err(Leave::thrown)?
        .to_string_lossy()
        .into_owned();
    // The child is this program running `start`, as the original's child is the original.
    // `env` puts the program in the child's place, so the command line names it as given.
    let env = cli.env();
    let node = env
        .get("STRADA_NODE_PATH")
        .filter(|path| !path.is_empty())
        .cloned()
        .unwrap_or_else(|| "node".to_owned());
    let process = Rc::new(Relaunch {
        inner: SystemProcess::new(env, "/usr/bin/env".to_owned(), Vec::new()),
        root: cli.paths.install_root.clone(),
        installed: crate::native::is_installed(&cli.paths.install_root, Path::new(&program)),
        node,
    });
    let marker = supervisor_death_marker_path(&cli.paths.config_root);
    let daemon = Daemon::new(
        DaemonOptions {
            entry_point: Some(program),
            args: Some(vec!["start".to_owned(), "--channel".to_owned(), channel]),
            ..DaemonOptions::default()
        },
        DaemonSurroundings {
            process: process.clone(),
            module_dir: path::join(&[&cli.module_dir, "..", "gateway"]),
            marker_path: Rc::new(move || marker.clone()),
            fetch: Rc::new(sb_net::net::Client::global()),
        },
    );
    daemon.start().await.map_err(Leave::Thrown)?;
    // A supervisor that gave up leaves once it has said so.
    while daemon.is_running() {
        sb_rt::sleep(500.0).await;
    }
    sb_rt::idle().await;
    match process.inner.exit_code() {
        0 => Ok(()),
        code => Err(Leave::Exit(code)),
    }
}

#[cfg(not(unix))]
async fn run_daemon(_cli: Rc<Cli>, _channel: String) -> Result<(), Leave> {
    Err(Leave::Thrown(
        "supervise is available only on Unix so far".to_owned(),
    ))
}
