//! Fakes and fixtures the updater's ported cases share.

#![allow(dead_code, clippy::type_complexity)]

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::path::Path;
use std::rc::Rc;
use std::sync::{OnceLock, PoisonError, RwLock};

use sb_app::core::auto_updater::{
    AutoUpdateConfig, AutoUpdater, AutoUpdaterOptions, BackgroundExecutorLike, CommandRunner,
    Machine, UpdateError,
};
use sb_app::core::channel_activity_registry::ChannelActivityRegistry;
use sb_config::config::config_types::UpdateChannel;
use sb_js::json::{self, Value};
use sb_log::logger::{self, LogEntry};
use sb_log::runtime_paths::Env;
use sb_proc::host::SystemHost;
use sb_replay::TempDir;
use sb_rt::Task;

/// Cases that read the log hold this alone; the others share it.
static LOG: RwLock<()> = RwLock::new(());

fn logger_file() -> &'static TempDir {
    static DIR: OnceLock<TempDir> = OnceLock::new();
    DIR.get_or_init(|| TempDir::new().unwrap())
}

/// One case on a kernel of its own.
pub fn run(body: impl Future<Output = ()> + 'static) {
    let _shared = LOG.read().unwrap_or_else(PoisonError::into_inner);
    sb_rt::run(body).unwrap();
}

/// The same, with the process's logger made and nothing else logging beside it.
pub fn run_logged(body: impl Future<Output = ()> + 'static) {
    let _alone = LOG.write().unwrap_or_else(PoisonError::into_inner);
    logger::create_logger("info", &logger_file().join("strada.log")).unwrap();
    sb_rt::run(body).unwrap();
}

/// The lines logged from here on are `logged_since(mark, ..)`.
pub struct LogMark(Vec<LogEntry>);

pub fn log_mark() -> LogMark {
    LogMark(logger::logger().unwrap().ring_buffer())
}

pub fn logged_since(mark: &LogMark) -> Vec<LogEntry> {
    let now = logger::logger().unwrap().ring_buffer();
    let last = mark.0.last();
    let from = last.map_or(0, |last| {
        now.iter().rposition(|e| e == last).map_or(0, |at| at + 1)
    });
    now[from..].to_vec()
}

pub fn messages(entries: &[LogEntry], level: &str) -> Vec<String> {
    entries
        .iter()
        .filter(|e| e.level.name() == level)
        .map(|e| e.message.to_string_lossy())
        .collect()
}

pub fn meta_text(entry: &LogEntry, key: &str) -> String {
    let meta = entry.meta.as_ref().unwrap();
    meta.get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

/// `JSON` of a member of a record, `text` of a string one.
pub fn field(value: &Value, key: &str) -> String {
    match value.get(key) {
        Some(Value::String(s)) => s.to_string_lossy(),
        Some(other) => json::stringify(other).unwrap(),
        None => String::new(),
    }
}

#[derive(Clone, Debug)]
pub struct Call {
    pub cmd: String,
    pub args: Vec<String>,
    pub timeout_ms: f64,
    pub cwd: Option<String>,
}

impl Call {
    pub fn line(&self) -> String {
        format!("{} {}", self.cmd, self.args.join(" "))
    }
}

pub type Calls = Rc<RefCell<Vec<Call>>>;

pub fn lines(calls: &Calls) -> Vec<String> {
    calls.borrow().iter().map(Call::line).collect()
}

/// The working directories of the calls that are `line`.
pub fn cwds_of(calls: &[Call], line: &str) -> Vec<String> {
    calls
        .iter()
        .filter(|c| c.line() == line)
        .map(|c| c.cwd.clone().unwrap_or_default())
        .collect()
}

pub fn ready<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

pub fn ok(output: impl Into<String>) -> Task<Result<String, UpdateError>> {
    ready(Ok(output.into()))
}

pub fn fail(message: &str) -> Task<Result<String, UpdateError>> {
    ready(Err(UpdateError::new(message)))
}

/// A command runner that records every call and answers with `answer`.
pub fn runner(
    calls: &Calls,
    answer: impl Fn(&Call) -> Task<Result<String, UpdateError>> + 'static,
) -> Rc<CommandRunner> {
    let calls = calls.clone();
    Rc::new(move |cmd, args, timeout_ms, cwd| {
        let call = Call {
            cmd: cmd.to_owned(),
            args: args.to_vec(),
            timeout_ms,
            cwd: cwd.map(str::to_owned),
        };
        calls.borrow_mut().push(call.clone());
        answer(&call)
    })
}

/// A runner that records nothing and answers every command with nothing.
pub fn silent() -> Rc<CommandRunner> {
    runner(&Calls::default(), |_| ok(""))
}

pub fn healthy() -> Rc<dyn Fn() -> Task<Result<(), UpdateError>>> {
    Rc::new(|| ready(Ok(())))
}

pub fn unhealthy(message: &'static str) -> Rc<dyn Fn() -> Task<Result<(), UpdateError>>> {
    Rc::new(move || ready(Err(UpdateError::new(message))))
}

pub struct Executor(pub Rc<Cell<bool>>);

impl BackgroundExecutorLike for Executor {
    fn has_running_tasks(&self) -> bool {
        self.0.get()
    }
}

pub fn config() -> AutoUpdateConfig {
    AutoUpdateConfig {
        enabled: true,
        interval_hours: 6.0,
        idle_timeout_min: 5.0,
        channel: UpdateChannel::Latest,
        notify: true,
        auto_restart: false,
        auto_restart_delay_ms: None,
        build_timeout_min: None,
    }
}

pub fn env(extra: &[(&str, &str)]) -> Env {
    let mut env = Env::new();
    env.insert("PATH".to_owned(), std::env::var("PATH").unwrap_or_default());
    for (key, value) in extra {
        env.insert((*key).to_owned(), (*value).to_owned());
    }
    env
}

/// `process`: its pid, and every `SIGTERM` it was sent.
pub fn machine(env: Env, terminate_self: Rc<dyn Fn()>) -> Machine {
    Machine {
        env,
        host: Rc::new(SystemHost::with_exec_path("node".to_owned())),
        pid: f64::from(std::process::id()),
        module_dir: "/nonexistent/dist/core".to_owned(),
        terminate_self,
    }
}

/// An updater over fakes; the fields of a case's own choosing are set before `build`.
pub struct Rig {
    pub config: AutoUpdateConfig,
    pub running: Rc<Cell<bool>>,
    pub env: Env,
    pub options: AutoUpdaterOptions,
    pub kills: Rc<Cell<usize>>,
    pub on_kill: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    pub notices: Rc<RefCell<Vec<String>>>,
    pub registry: Rc<ChannelActivityRegistry>,
}

impl Rig {
    pub fn new(install_root: &str, state_root: &str) -> Self {
        Self {
            config: config(),
            running: Rc::default(),
            env: env(&[]),
            options: AutoUpdaterOptions {
                install_root: Some(install_root.to_owned()),
                state_root: Some(state_root.to_owned()),
                ..AutoUpdaterOptions::default()
            },
            kills: Rc::default(),
            on_kill: Rc::default(),
            notices: Rc::default(),
            registry: Rc::new(ChannelActivityRegistry::new(Some(0.0), None, None)),
        }
    }

    pub fn build(&self) -> AutoUpdater {
        let kills = self.kills.clone();
        let on_kill = self.on_kill.clone();
        let updater = AutoUpdater::new(
            self.config.clone(),
            self.registry.clone(),
            Rc::new(Executor(self.running.clone())),
            machine(
                self.env.clone(),
                Rc::new(move || {
                    kills.set(kills.get() + 1);
                    if let Some(on_kill) = on_kill.borrow().as_ref() {
                        on_kill();
                    }
                }),
            ),
            self.options.clone(),
        );
        let notices = self.notices.clone();
        updater.set_notify_fn(move |m| notices.borrow_mut().push(m.to_string_lossy()));
        updater
    }

    pub fn said(&self) -> String {
        self.notices.borrow().join("\n")
    }
}

pub fn write(path: &str, text: &str) {
    if let Some(parent) = Path::new(path).parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, text).unwrap();
}

pub fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap()
}

pub fn mkdir(path: &str) {
    std::fs::create_dir_all(path).unwrap();
}

pub fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

pub fn now() -> f64 {
    sb_rt::date_now()
}

/// `vi.advanceTimersByTimeAsync`, under virtual time.
pub async fn advance(ms: u64) {
    sb_rt::sleep(ms as f64).await;
    // The microtasks the timers that rang queued.
    sb_rt::set_immediate().await;
}
