//! What the ports of W10-BOOT1's boot module tests share.

#![allow(dead_code, clippy::unwrap_used, clippy::disallowed_methods)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_config::config::config::load_config;
use sb_config::config::config_types::Config;
use sb_js::json::{Object, Value};
use sb_log::logger::{Level, Logger, LoggerConfig};
pub use sb_replay::TempDir;

/// Drives the future on the product's executor.
pub fn run<T: 'static>(future: impl Future<Output = T> + 'static) -> T {
    let out = Rc::new(RefCell::new(None));
    let kept = out.clone();
    sb_rt::run(async move {
        let value = future.await;
        *kept.borrow_mut() = Some(value);
    })
    .unwrap();
    out.borrow_mut().take().unwrap()
}

/// Waits up to a minute for a state.
pub async fn until(what: &str, ready: impl Fn() -> bool) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !ready() {
        assert!(std::time::Instant::now() < end, "timed out: {what}");
        sb_rt::sleep(10.0).await;
    }
}

/// A logger of this test's own, at `debug`, whose lines are read from its ring.
pub fn logger() -> &'static Logger {
    let dir: &'static TempDir = Box::leak(Box::new(TempDir::new().unwrap()));
    let mut config = LoggerConfig::new("debug", dir.join("test.log").into());
    config.console = Box::new(std::io::sink());
    Box::leak(Box::new(Logger::new(config).unwrap()))
}

/// The messages logged at `level`.
pub fn lines(logger: &Logger, level: Level) -> Vec<String> {
    logger
        .ring_buffer()
        .into_iter()
        .filter(|entry| entry.level == level)
        .map(|entry| entry.message.to_string_lossy())
        .collect()
}

/// The meta of each line with this level and message.
pub fn metas(logger: &Logger, level: Level, message: &str) -> Vec<Object> {
    logger
        .ring_buffer()
        .into_iter()
        .filter(|entry| entry.level == level && entry.message.to_string_lossy() == message)
        .map(|entry| entry.meta.unwrap_or_default())
        .collect()
}

pub fn text(object: &Object, key: &str) -> String {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
        .unwrap_or_else(|| panic!("no string {key} in {object:?}"))
}

pub fn number(object: &Object, key: &str) -> f64 {
    match object.get(key) {
        Some(Value::Number(n)) => *n,
        other => panic!("no number {key}: {other:?}"),
    }
}

/// The configuration the product loads from a key, a project path and `env`.
pub fn config(env: &[(&str, &str)]) -> Config {
    let project = std::env::temp_dir().to_string_lossy().into_owned();
    let key = "invented".to_owned() + "-anthropic";
    let mut map = sb_log::runtime_paths::Env::new();
    for (name, value) in [
        ("ANTHROPIC_API_KEY", key.as_str()),
        ("UNITY_PROJECT_PATH", project.as_str()),
    ]
    .into_iter()
    .chain(env.iter().copied())
    {
        map.insert(name.into(), value.into());
    }
    (*load_config(Some(&map)).unwrap()).clone()
}

/// Awaits `future`, failing after a minute instead of hanging.
pub async fn within<T: 'static>(what: &str, future: impl Future<Output = T> + 'static) -> T {
    let out = Rc::new(RefCell::new(None));
    let kept = out.clone();
    drop(sb_rt::start(async move {
        let value = future.await;
        *kept.borrow_mut() = Some(value);
    }));
    until(what, || out.borrow().is_some()).await;
    out.borrow_mut().take().unwrap()
}

/// The process's logger, which the providers and the engine write through; `createLogger` of
/// the original. `/api/logs`' ring shows its lines.
pub fn global_logger() -> &'static Logger {
    static DIR: std::sync::OnceLock<TempDir> = std::sync::OnceLock::new();
    let dir = DIR.get_or_init(|| TempDir::new().unwrap());
    sb_log::logger::create_logger_with_console(
        "debug",
        &dir.join("global.log"),
        Box::new(std::io::sink()),
    )
    .unwrap()
}

/// Providers that start no program: `codex --version` answers from here.
pub fn provider_deps(
    http: sb_providers::agents::providers::http::Http,
) -> sb_providers::agents::providers::openai::ProviderDeps {
    sb_providers::agents::providers::openai::ProviderDeps {
        http,
        env: Default::default(),
        spawn_sync: std::rc::Rc::new(NoSpawn),
    }
}

struct NoSpawn;

impl sb_providers::common::cli_process::SpawnSync for NoSpawn {
    fn spawn_sync(
        &self,
        _: &str,
        _: &[&str],
        _: sb_providers::common::cli_process::SyncOptions,
    ) -> Result<sb_providers::common::cli_process::SyncResult, sb_contracts::AppError> {
        Err(sb_contracts::AppError::new("no test starts a program"))
    }
}
