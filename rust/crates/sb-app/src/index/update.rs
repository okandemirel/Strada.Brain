//! `src/index.ts`, lines 863-894, the updater the CLI builds, and the `update` and
//! `version-info` commands that use it.

use std::rc::Rc;

use sb_contracts::core::auto_updater::{LocalRuntimeInspection, RuntimeProcessInfo};
use sb_js::json::Value;
use sb_js::{number, path};
use sb_proc::host::SystemHost;
use sb_rt::start;

use super::{Cli, Leave, modules};
use crate::core::auto_updater::{
    AutoUpdateConfig, AutoUpdater, AutoUpdaterOptions, BackgroundExecutorLike, Machine,
};
use crate::core::channel_activity_registry::ChannelActivityRegistry;

/// `{ hasRunningTasks: () => false }`.
struct NoTasks;

impl BackgroundExecutorLike for NoTasks {
    fn has_running_tasks(&self) -> bool {
        false
    }
}

/// What the commands take where the configuration cannot be loaded.
fn fallback_config() -> AutoUpdateConfig {
    AutoUpdateConfig {
        enabled: true,
        interval_hours: 6.0,
        idle_timeout_min: 5.0,
        channel: sb_config::config::config_types::UpdateChannel::Latest,
        notify: false,
        auto_restart: false,
        auto_restart_delay_ms: None,
        build_timeout_min: None,
    }
}

/// `process`, as the updater sees it.
fn machine(cli: &Cli) -> Machine {
    let env = cli.env();
    let node = env
        .get("STRADA_NODE_PATH")
        .filter(|node| !node.is_empty())
        .cloned()
        .unwrap_or_else(|| "node".to_owned());
    Machine {
        env,
        host: Rc::new(SystemHost::with_exec_path(node)),
        pid: f64::from(std::process::id()),
        module_dir: cli.module_dir.clone(),
        terminate_self: Rc::new(terminate_self),
    }
}

fn terminate_self() {
    #[cfg(unix)]
    crate::core::bootstrap::compose::product::kill_self("SIGTERM");
}

pub async fn create_cli_auto_updater(
    cli: Rc<Cli>,
    config: Option<AutoUpdateConfig>,
) -> Result<AutoUpdater, Leave> {
    // `await import` of the updater and of the activity registry.
    sb_rt::yield_now().await;
    sb_rt::yield_now().await;
    let env = cli.env();
    let loaded = sb_config::config::config::load_process_config(&env).ok();
    let config = config.unwrap_or_else(|| {
        loaded.map_or_else(fallback_config, |c| AutoUpdateConfig::from(&c.auto_update))
    });
    Ok(AutoUpdater::new(
        config,
        Rc::new(ChannelActivityRegistry::new(None, None, None)),
        Rc::new(NoTasks),
        machine(&cli),
        AutoUpdaterOptions::default(),
    ))
}

/// The runtime running from another checkout, if the listing has one.
fn foreign_runtime<'a>(
    inspection: &'a LocalRuntimeInspection,
    install_root: &str,
) -> Option<&'a RuntimeProcessInfo> {
    let resolve = |p: &str| path::resolve(&[p], modules::current_dir);
    inspection.runtimes.iter().find(|runtime| {
        runtime
            .cwd
            .as_ref()
            .is_some_and(|cwd| resolve(cwd) != resolve(install_root))
    })
}

/// A version as a template literal renders it.
fn version_text(version: Option<&Value>) -> String {
    match version {
        Some(Value::String(s)) => s.to_string_lossy(),
        Some(Value::Number(n)) => number::number_to_string(*n),
        Some(Value::Bool(b)) => b.to_string(),
        _ => "null".to_owned(),
    }
}

/// The action of `update`.
pub async fn update_command(cli: Rc<Cli>, check: bool) -> Result<(), Leave> {
    let updater = start(create_cli_auto_updater(cli.clone(), None)).await?;
    let result = updater.check_for_update().await;
    let inspection = updater
        .inspect_local_runtimes()
        .await
        .map_err(Leave::thrown)?;
    let root = updater.get_install_root().to_owned();
    let foreign = foreign_runtime(&inspection, &root);

    if let Some(error) = result.error.as_ref().filter(|e| !e.is_empty()) {
        cli.error(&format!("\u{274c} Could not check for updates: {error}"));
        return Err(Leave::Exit(1));
    }

    if !result.available {
        cli.log(&format!(
            "\u{2705} Strada Brain is up to date (v{}) at {root}.",
            result.current_version
        ));
        if let Some(foreign) = foreign {
            let from = foreign
                .cwd
                .clone()
                .unwrap_or_else(|| "an unknown working directory".to_owned());
            cli.log(&format!(
                "\u{26a0}\u{fe0f} Active local runtime is from {from} (PID {}). This install is current, but that checkout was not updated by this command.",
                number::number_to_string(foreign.pid)
            ));
        }
        return Ok(());
    }

    cli.log(&format!(
        "\u{1f504} Update available: v{} \u{2192} v{}",
        result.current_version,
        version_text(result.latest_version.as_ref())
    ));
    if check {
        return Ok(());
    }

    cli.log("Updating...");
    // The updater explains a skipped update through its notices.
    let output = cli.output.clone();
    updater.set_notify_fn(move |message| {
        output.log(&format!("\u{2139}\u{fe0f} {}", message.to_string_lossy()));
    });
    // `process.exit(1)` of an update that was not applied is inside the `try`, and not caught.
    let applied: Result<bool, String> = async {
        if !updater.perform_update().await.map_err(|e| e.to_string())? {
            // "Already running" only when a live update really holds the lock.
            cli.error(if updater.was_locked_out() {
                "\u{26a0}\u{fe0f} Another Strada update is already running for this install. Try again after it finishes."
            } else {
                "\u{26a0}\u{fe0f} The update was not applied."
            });
            return Ok(false);
        }
        cli.log(&format!("\u{2705} Updated successfully at {root}."));
        let notice = updater
            .get_post_update_notice()
            .await
            .map_err(|e| e.to_string())?;
        match notice.filter(|n| !n.is_empty()) {
            Some(notice) => cli.log(&format!("\u{26a0}\u{fe0f} {}", notice.to_string_lossy())),
            None => cli.log("Please restart with `strada start`."),
        }
        Ok(true)
    }
    .await;
    match applied {
        Ok(true) => Ok(()),
        Ok(false) => Err(Leave::Exit(1)),
        Err(message) => {
            cli.error(&format!("\u{274c} Update failed: {message}"));
            Err(Leave::Exit(1))
        }
    }
}

/// The action of `version-info`.
pub async fn version_info_command(cli: Rc<Cli>) -> Result<(), Leave> {
    let env = cli.env();
    let updater = start(create_cli_auto_updater(cli.clone(), None)).await?;
    let channel = sb_config::config::config::load_process_config(&env)
        .map_or_else(|_| "latest", |c| c.auto_update.channel.as_str());
    let current = updater.get_current_version();
    let method = updater.detect_install_method();
    let root = updater.get_install_root().to_owned();

    cli.log(&format!("Strada Brain v{current}"));
    cli.log(&format!("Install method: {}", method.as_str()));
    cli.log(&format!("Install root: {root}"));
    cli.log(&format!("Update channel: {channel}"));

    let inspection = updater
        .inspect_local_runtimes()
        .await
        .map_err(Leave::thrown)?;
    let foreign = foreign_runtime(&inspection, &root);
    let at = |runtime: &RuntimeProcessInfo| {
        runtime
            .cwd
            .clone()
            .unwrap_or_else(|| "unknown working directory".to_owned())
    };
    let pid = |runtime: &RuntimeProcessInfo| number::number_to_string(runtime.pid);

    if let Some(matching) = &inspection.matching_runtime {
        cli.log(&format!(
            "Active local runtime: PID {} from this install root.",
            pid(matching)
        ));
    } else if let Some(active) = inspection.runtimes.first() {
        cli.log(&format!(
            "Active local runtime: PID {} from {}.",
            pid(active),
            at(active)
        ));
    } else {
        cli.log("Active local runtime: none detected.");
    }
    if let Some(foreign) = foreign
        && inspection
            .matching_runtime
            .as_ref()
            .is_none_or(|matching| foreign.pid != matching.pid)
    {
        cli.log(&format!(
            "Other local runtime: PID {} from {}.",
            pid(foreign),
            at(foreign)
        ));
    }

    let result = updater.check_for_update().await;
    if let Some(error) = result.error.as_ref().filter(|e| !e.is_empty()) {
        cli.log(&format!("Could not check for updates: {error}"));
    } else if result.available {
        cli.log(&format!(
            "Update available: v{}",
            version_text(result.latest_version.as_ref())
        ));
    } else {
        cli.log("Up to date.");
    }
    Ok(())
}
