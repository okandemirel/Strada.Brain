//! `core/auto-updater.ts`: checks for a newer Strada, installs it, proves it boots, rolls it back
//! when it does not, and restarts the daemon onto it once nothing is running.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use async_trait::async_trait;
use sb_config::config::config_types as config;
use sb_contracts::AppError;
use sb_contracts::core::auto_updater::UpdateCheckResult;
use sb_contracts::traits::UpdateControl;
use sb_js::json::Value;
use sb_js::{JsString, Regex, number, path};
use sb_log::runtime_paths::Env;
use sb_proc::host::Host;
use sb_rt::{Task, TimerHandle, start};

use crate::core::channel_activity_registry::ChannelActivityRegistry;
use crate::core::update_history::clear_update_hold;

mod error;
#[cfg(feature = "test-hooks")]
mod hooks;
pub(crate) mod js;
mod lock;
mod process;
mod records;
mod runtime_inspect;
mod scheduler;
mod source;

pub use error::UpdateError;
#[cfg(feature = "test-hooks")]
pub use hooks::refuse_writes_under;
pub use process::{CommandRunner, SpawnWithTimeoutOptions, spawn_with_timeout};
pub use runtime_inspect::{
    ProcessLine, parse_lsof_cwd, parse_ps_runtime_processes, parse_windows_runtime_processes,
};
pub use sb_contracts::core::auto_updater::{LocalRuntimeInspection, RuntimeProcessInfo};
pub use sb_rt::core::process_start_time::read_process_start_time;

pub(crate) const UPDATE_TIMEOUT: f64 = 5.0 * 60.0 * 1000.0;
/// Boot smoke budget: the script gives the daemon 120 s to answer, plus shutdown.
pub(crate) const BOOT_SMOKE_TIMEOUT: f64 = 5.0 * 60.0 * 1000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallMethod {
    NpmGlobal,
    NpmLocal,
    Git,
}

impl InstallMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NpmGlobal => "npm-global",
            Self::NpmLocal => "npm-local",
            Self::Git => "git",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AutoUpdateConfig {
    pub enabled: bool,
    pub interval_hours: f64,
    pub idle_timeout_min: f64,
    pub channel: config::UpdateChannel,
    pub notify: bool,
    pub auto_restart: bool,
    pub auto_restart_delay_ms: Option<f64>,
    /// Minutes each install or build step of an update may take.
    pub build_timeout_min: Option<f64>,
}

impl From<&config::AutoUpdateConfig> for AutoUpdateConfig {
    fn from(config: &config::AutoUpdateConfig) -> Self {
        Self {
            enabled: config.enabled,
            interval_hours: config.interval_hours,
            idle_timeout_min: config.idle_timeout_min,
            channel: config.channel,
            notify: config.notify,
            auto_restart: config.auto_restart,
            auto_restart_delay_ms: None,
            build_timeout_min: config.build_timeout_min,
        }
    }
}

/// What the updater asks of the background executor.
pub trait BackgroundExecutorLike {
    fn has_running_tasks(&self) -> bool;
}

/// What the original takes from `process`.
#[derive(Clone)]
pub struct Machine {
    /// `process.env`.
    pub env: Env,
    /// Spawns the commands; says the platform and `process.execPath`.
    pub host: Rc<dyn Host>,
    /// `process.pid`.
    pub pid: f64,
    /// The folder the original's module is in, `dist/core` of the install.
    pub module_dir: String,
    /// `process.kill(process.pid, "SIGTERM")`.
    pub terminate_self: Rc<dyn Fn()>,
}

type Ready = Task<Result<(), UpdateError>>;

/// Stands in for the listing of the running local runtimes.
pub type RuntimeInspector = dyn Fn() -> Task<Result<Vec<RuntimeProcessInfo>, UpdateError>>;

/// What the original's options replace; each is the updater's own way when absent.
#[derive(Clone, Default)]
pub struct AutoUpdaterOptions {
    pub install_root: Option<String>,
    pub global_npm_root_resolver: Option<Rc<dyn Fn() -> Option<String>>>,
    pub command_runner: Option<Rc<CommandRunner>>,
    pub source_launcher_refresher: Option<Rc<dyn Fn() -> Ready>>,
    pub is_daemon_process: Option<Rc<dyn Fn() -> bool>>,
    pub health_checker: Option<Rc<dyn Fn() -> Ready>>,
    pub runtime_inspector: Option<Rc<RuntimeInspector>>,
    /// The writable config root the lock lives under. Default: this install's.
    pub state_root: Option<String>,
}

/// What a check found, with the values the original holds before they become text.
#[derive(Clone, Debug)]
pub(crate) struct Check {
    pub available: bool,
    pub current_version: Value,
    pub latest_version: Value,
    /// The remote commit a git check found; absent for a package.
    pub latest_revision: Option<Value>,
    pub error: Option<JsString>,
}

impl Check {
    fn failed(current_version: Value, error: JsString) -> Self {
        Self {
            available: false,
            current_version,
            latest_version: Value::Null,
            latest_revision: None,
            error: Some(error),
        }
    }

    /// `latestRevision ?? latestVersion`.
    pub(crate) fn target(&self) -> Value {
        js::present(self.latest_revision.as_ref())
            .unwrap_or(&self.latest_version)
            .clone()
    }

    /// `if (result.error)`.
    pub(crate) fn error(&self) -> Option<&JsString> {
        self.error.as_ref().filter(|e| !e.is_empty())
    }

    pub(crate) fn public(&self, held_back: Option<JsString>) -> UpdateCheckResult {
        let text = |v: &Value| (!matches!(v, Value::Null)).then(|| js::text(v).to_string_lossy());
        UpdateCheckResult {
            available: self.available,
            current_version: js::text(&self.current_version).to_string_lossy(),
            latest_version: (!matches!(self.latest_version, Value::Null))
                .then(|| self.latest_version.clone()),
            latest_revision: self.latest_revision.as_ref().map(text),
            held_back: held_back.map(|h| h.to_string_lossy()),
            error: self.error.as_ref().map(JsString::to_string_lossy),
        }
    }
}

pub(crate) type NotifyFn = Rc<dyn Fn(&JsString)>;

pub(crate) struct Inner {
    pub(crate) config: AutoUpdateConfig,
    pub(crate) registry: Rc<ChannelActivityRegistry>,
    pub(crate) executor: Rc<dyn BackgroundExecutorLike>,
    pub(crate) machine: Machine,
    pub(crate) options: AutoUpdaterOptions,
    install_root: String,
    pub(crate) state_root: RefCell<Option<String>>,
    install_method: Cell<Option<InstallMethod>>,
    pub(crate) interval: RefCell<Option<TimerHandle>>,
    pub(crate) pending_version: RefCell<Value>,
    /// The commit (git) or version (npm) the last check found.
    pub(crate) pending_target: RefCell<Value>,
    /// The hold this process last announced.
    pub(crate) announced_hold_at: RefCell<Value>,
    pub(crate) idle_check: RefCell<Option<TimerHandle>>,
    pub(crate) notify_fn: RefCell<Option<NotifyFn>>,
    /// Exactly what this updater wrote, so release only ever removes our lock.
    pub(crate) held_lock_body: RefCell<Option<String>>,
    pub(crate) held_legacy_lock_body: RefCell<Option<String>>,
    pub(crate) locked_out: Cell<bool>,
    pub(crate) deferred_for_local_changes: Cell<bool>,
    pub(crate) restart: RefCell<scheduler::Restart>,
    pub(crate) update_in_flight: Cell<bool>,
    pub(crate) stopped: Cell<bool>,
}

/// One updater; a clone is the same one.
#[derive(Clone)]
pub struct AutoUpdater(pub(crate) Rc<Inner>);

impl AutoUpdater {
    pub fn new(
        config: AutoUpdateConfig,
        registry: Rc<ChannelActivityRegistry>,
        executor: Rc<dyn BackgroundExecutorLike>,
        machine: Machine,
        options: AutoUpdaterOptions,
    ) -> Self {
        let install_root = options
            .install_root
            .clone()
            .unwrap_or_else(|| Self::resolve_install_root(&machine.module_dir));
        let state_root = options.state_root.clone();
        Self(Rc::new(Inner {
            config,
            registry,
            executor,
            machine,
            options,
            install_root,
            state_root: RefCell::new(state_root),
            install_method: Cell::new(None),
            interval: RefCell::default(),
            pending_version: RefCell::new(Value::Null),
            pending_target: RefCell::new(Value::Null),
            announced_hold_at: RefCell::new(Value::Null),
            idle_check: RefCell::default(),
            notify_fn: RefCell::default(),
            held_lock_body: RefCell::default(),
            held_legacy_lock_body: RefCell::default(),
            locked_out: Cell::new(false),
            deferred_for_local_changes: Cell::new(false),
            restart: RefCell::default(),
            update_in_flight: Cell::new(false),
            stopped: Cell::new(false),
        }))
    }

    /// Two levels above the folder of the module.
    pub fn resolve_install_root(module_dir: &str) -> String {
        path::resolve(&[module_dir, "..", ".."], || {
            std::env::current_dir()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
    }

    pub fn get_install_root(&self) -> &str {
        &self.0.install_root
    }

    pub fn detect_install_method(&self) -> InstallMethod {
        if let Some(method) = self.0.install_method.get() {
            return method;
        }
        let git = path::join(&[self.get_install_root(), ".git"]);
        let method = if std::path::Path::new(&git).exists() {
            InstallMethod::Git
        } else if self
            .resolve_global_npm_root()
            .is_some_and(|root| !root.is_empty() && is_within_path(self.get_install_root(), &root))
        {
            InstallMethod::NpmGlobal
        } else {
            InstallMethod::NpmLocal
        };
        self.0.install_method.set(Some(method));
        method
    }

    pub fn parse_version_from_output(output: &str) -> Option<String> {
        let trimmed = sb_js::trim(output);
        let mut version = Regex::new(r"^\d+\.\d+\.\d+", "").ok()?;
        if !version.test(trimmed).unwrap_or(false) {
            return None;
        }
        trimmed.split(sb_js::is_js_space).next().map(str::to_owned)
    }

    pub fn is_newer_version(current: &str, remote: &str) -> bool {
        let parts = |v: &str| {
            let mut parts = v.split('.').map(number::to_number);
            [parts.next(), parts.next(), parts.next()]
        };
        let [c_major, c_minor, c_patch] = parts(current);
        let [r_major, r_minor, r_patch] = parts(remote);
        // `!==`, where a part that is missing equals only another that is.
        let differ = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (Some(a), Some(b)) => a != b,
            (None, None) => false,
            _ => true,
        };
        let above = |a: Option<f64>, b: Option<f64>| a.unwrap_or(0.0) > b.unwrap_or(0.0);
        if differ(r_major, c_major) {
            return above(r_major, c_major);
        }
        if differ(r_minor, c_minor) {
            return above(r_minor, c_minor);
        }
        above(r_patch, c_patch)
    }

    /// `pkg.version ?? "0.0.0"`, whatever it is.
    pub(crate) fn current_version_value(&self) -> Value {
        let pkg = js::read_json(&path::join(&[self.get_install_root(), "package.json"]));
        match pkg {
            // `null.version` throws.
            Some(Value::Null) | None => Value::from("0.0.0"),
            Some(pkg) => js::present(pkg.get("version"))
                .cloned()
                .unwrap_or_else(|| Value::from("0.0.0")),
        }
    }

    pub fn get_current_version(&self) -> String {
        js::text(&self.current_version_value()).to_string_lossy()
    }

    /// Proves the thing that was just installed runs: the boot smoke when the install carries
    /// it, `--version` otherwise.
    pub(crate) fn run_post_update_health_check(&self) -> Task<Result<(), UpdateError>> {
        let me = self.clone();
        start(async move {
            if let Some(check) = &me.0.options.health_checker {
                return check().await;
            }
            let root = me.get_install_root();
            let dist_index = path::join(&[root, "dist", "index.js"]);
            if !std::path::Path::new(&dist_index).exists() {
                return Ok(());
            }
            let boot_smoke = path::join(&[root, "scripts", "ci", "boot-smoke.mjs"]);
            let node = me.0.machine.host.exec_path();
            if std::path::Path::new(&boot_smoke).exists() {
                me.run_command(&node, &[&boot_smoke], BOOT_SMOKE_TIMEOUT, Some(root))
                    .await?;
                return Ok(());
            }
            me.run_command(&node, &[&dist_index, "--version"], 30_000.0, Some(root))
                .await?;
            Ok(())
        })
    }

    pub(crate) fn refresh_source_launcher_bindings(&self) -> Task<Result<(), UpdateError>> {
        let me = self.clone();
        start(async move {
            if let Some(refresh) = &me.0.options.source_launcher_refresher {
                return refresh().await;
            }
            if me
                .0
                .machine
                .env
                .get("STRADA_LAUNCHER_PATH")
                .is_none_or(String::is_empty)
            {
                return Ok(());
            }
            let root = me.get_install_root();
            let launcher = path::join(&[root, "scripts", "source-launcher.mjs"]);
            if !std::path::Path::new(&launcher).exists() {
                return Ok(());
            }
            let node = me.0.machine.host.exec_path();
            me.run_command(
                &node,
                &[&launcher, "refresh-command-bindings"],
                UPDATE_TIMEOUT,
                Some(root),
            )
            .await?;
            Ok(())
        })
    }

    pub fn check_for_update(&self) -> Task<UpdateCheckResult> {
        let check = self.check_body();
        start(async move { check.await.public(None) })
    }

    /// `checkForUpdate`, with what it found as the original holds it.
    pub(crate) fn check(&self) -> Task<Check> {
        start(self.check_body())
    }

    fn check_body(&self) -> impl Future<Output = Check> + use<> {
        let me = self.clone();
        async move {
            let current = me.current_version_value();
            let method = me.detect_install_method();
            let found = if method == InstallMethod::Git {
                me.check_git(current.clone()).await
            } else {
                me.check_npm(current.clone()).await
            };
            found.unwrap_or_else(|error| Check::failed(current, error.message()))
        }
    }

    pub fn perform_update(&self) -> Task<Result<bool, UpdateError>> {
        let me = self.clone();
        start(async move {
            if !me.acquire_lock()? {
                return Ok(false);
            }
            me.0.update_in_flight.set(true);
            let method = me.detect_install_method();
            let updated = if method == InstallMethod::Git {
                me.perform_git_update().await
            } else {
                me.perform_npm_update(method).await
            };
            if matches!(updated, Ok(true)) {
                clear_update_hold(&me.get_update_records_root());
            }
            me.0.update_in_flight.set(false);
            me.release_lock();
            updated
        })
    }
}

/// Whether `target` is somewhere under `parent`.
fn is_within_path(target: &str, parent: &str) -> bool {
    let relative = path::relative(parent, target, || {
        std::env::current_dir()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    !relative.is_empty() && !relative.starts_with("..") && !path::is_absolute(&relative)
}

#[async_trait(?Send)]
impl UpdateControl for AutoUpdater {
    async fn request_immediate_check(&self) -> Result<UpdateCheckResult, AppError> {
        AutoUpdater::request_immediate_check(self)
            .await
            .map_err(|error| AppError {
                name: match &error {
                    UpdateError::Js { name, .. } => (*name).to_owned(),
                    _ => "Error".to_owned(),
                },
                message: error.message().to_string_lossy(),
                code: error.code().map(str::to_owned),
                spend: None,
                class: None,
            })
    }
}
