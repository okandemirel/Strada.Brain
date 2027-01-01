//! `gateway/daemon.ts`: keeps the app running: restarts it after a crash with a growing delay,
//! stops it gracefully on `SIGTERM` and `SIGINT`, and says so when it gives up.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_js::json::Value;
use sb_js::{number, path};
use sb_log::logger::{Logger, Meta, NotInitialized, get_logger};
use sb_log::runtime_paths::Env;
use sb_net::net::Fetch;
use sb_rt::{Task, TimerHandle, date_now, set_timeout, start};

use super::supervisor_death::{
    LastExit, SupervisorDeathOptions, SupervisorDeathReport, announce_supervisor_death,
    describe_supervisor_death, telegram_chat_ids_from_env,
};

#[cfg_attr(windows, path = "daemon/system_windows.rs")]
mod system;
pub use system::SystemProcess;

/// The IPC message a supervising parent sends to ask for a graceful shutdown
/// (`core/shutdown-handlers.ts`), as its JSON.
pub const SHUTDOWN_IPC_MESSAGE: &str = r#"{"type":"strada:shutdown"}"#;

/// What a child of the daemon reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DaemonChildEvent {
    Exit {
        /// Windows' codes are unsigned: a crash is `3221225477`.
        code: Option<i64>,
        signal: Option<String>,
    },
    /// The `error` event: the message of the error.
    Error(String),
}

/// A forked child.
pub trait DaemonChild {
    fn pid(&self) -> Option<i32>;
    fn kill(&self, signal: &str);
    /// The IPC channel is open.
    fn connected(&self) -> bool;
    /// `send(SHUTDOWN_IPC_MESSAGE, callback)`; `done` hears whether it failed.
    fn send_shutdown(&self, done: Box<dyn FnOnce(bool)>);
}

/// Who hears a child. Never called inside [`DaemonProcess::fork`].
pub type DaemonListener = Rc<dyn Fn(DaemonChildEvent)>;

/// What the original takes from `process` and `child_process`.
pub trait DaemonProcess {
    /// `process.env`.
    fn env(&self) -> Env;
    fn platform(&self) -> String;
    /// `fork(entry, args, { stdio: "inherit", env })`.
    fn fork(
        &self,
        entry_point: &str,
        args: &[String],
        env: Env,
        listener: DaemonListener,
    ) -> Rc<dyn DaemonChild>;
    /// `process.on(signal, handler)`.
    fn on_signal(&self, signal: &'static str, handler: Rc<dyn Fn()>);
    /// `process.exitCode = code`.
    fn set_exit_code(&self, code: i32);
    /// `process.exit(code)`.
    fn exit(&self, code: i32);
}

#[derive(Clone, Default)]
pub struct DaemonOptions {
    pub entry_point: Option<String>,
    pub args: Option<Vec<String>>,
    pub max_restarts: Option<f64>,
    pub base_delay: Option<f64>,
    pub max_delay: Option<f64>,
    /// For tests; the process's otherwise.
    pub platform: Option<String>,
}

/// What the daemon needs from around it.
#[derive(Clone)]
pub struct DaemonSurroundings {
    pub process: Rc<dyn DaemonProcess>,
    /// The folder the original's module is in, `dist/gateway` of the install.
    pub module_dir: String,
    /// Where the next boot looks for the marker.
    pub marker_path: Rc<dyn Fn() -> String>,
    pub fetch: Rc<dyn Fetch>,
}

/// The `once("exit")` listeners of one child, which hear it after the daemon's own.
type ExitListeners = Rc<RefCell<Vec<Box<dyn FnOnce()>>>>;

#[derive(Clone)]
struct Watched {
    child: Rc<dyn DaemonChild>,
    on_exit: ExitListeners,
}

struct Inner {
    around: DaemonSurroundings,
    child: RefCell<Option<Watched>>,
    running: Cell<bool>,
    restart_count: Cell<f64>,
    max_restarts: f64,
    base_delay: f64,
    max_delay: f64,
    entry_point: String,
    args: Vec<String>,
    restart_timer: RefCell<Option<TimerHandle>>,
    signal_handlers_registered: Cell<bool>,
    platform: String,
}

#[derive(Clone)]
pub struct Daemon(Rc<Inner>);

fn logger() -> Result<&'static Logger, NotInitialized> {
    get_logger()
}

fn info(message: &str, meta: Option<Meta>) {
    if let Ok(logger) = logger() {
        let _ = logger.info(message, meta);
    }
}

fn error(message: &str, meta: Option<Meta>) {
    if let Ok(logger) = logger() {
        let _ = logger.error(message, meta);
    }
}

fn warn(message: &str, meta: Option<Meta>) {
    if let Ok(logger) = logger() {
        let _ = logger.warn(message, meta);
    }
}

impl Daemon {
    pub fn new(options: DaemonOptions, around: DaemonSurroundings) -> Self {
        let platform = options
            .platform
            .unwrap_or_else(|| around.process.platform());
        let entry_point = options.entry_point.unwrap_or_else(|| {
            path::resolve(&[&around.module_dir, "..", "index.js"], || {
                std::env::current_dir()
                    .map(|d| d.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
        });
        Self(Rc::new(Inner {
            around,
            child: RefCell::default(),
            running: Cell::new(false),
            restart_count: Cell::new(0.0),
            max_restarts: options.max_restarts.unwrap_or(10.0),
            base_delay: options.base_delay.unwrap_or(1000.0),
            max_delay: options.max_delay.unwrap_or(60_000.0),
            entry_point,
            args: options.args.unwrap_or_else(|| vec!["start".to_owned()]),
            restart_timer: RefCell::default(),
            signal_handlers_registered: Cell::new(false),
            platform,
        }))
    }

    /// Spawns the child and watches it.
    pub fn start(&self) -> Task<Result<(), String>> {
        let done = Task::pending();
        if let Err(not_initialized) = logger() {
            done.settle(Err(not_initialized.to_string()));
            return done;
        }
        self.0.running.set(true);
        self.0.restart_count.set(0.0);
        let mut meta = Meta::new();
        meta.insert("entryPoint", self.0.entry_point.as_str());
        meta.insert(
            "args",
            Value::Array(self.0.args.iter().map(|a| a.as_str().into()).collect()),
        );
        meta.insert("maxRestarts", Value::Number(self.0.max_restarts));
        info("Daemon starting", Some(meta));
        self.spawn_child();
        self.setup_signal_handlers();
        done.settle(Ok(()));
        done
    }

    /// Stops the child gracefully, and the daemon with it.
    pub fn stop(&self) -> Task<Result<(), String>> {
        let done = Task::pending();
        if let Err(not_initialized) = logger() {
            done.settle(Err(not_initialized.to_string()));
            return done;
        }
        self.0.running.set(false);
        if let Some(timer) = self.0.restart_timer.take() {
            timer.clear();
        }
        let Some(Watched { child, on_exit }) = self.0.child.borrow().clone() else {
            done.settle(Ok(()));
            return done;
        };
        info("Daemon stopping child process...", None);
        let me = self.clone();
        let forced = done.clone();
        let force_kill = set_timeout(10_000.0, move || {
            me.kill_current("SIGKILL");
            forced.settle(Ok(()));
        });
        let me = self.clone();
        let exited = done.clone();
        on_exit.borrow_mut().push(Box::new(move || {
            force_kill.clear();
            me.0.child.take();
            exited.settle(Ok(()));
        }));
        // On Windows every kill is a termination, so the IPC channel carries the request.
        if self.0.platform == "win32" && child.connected() {
            let me = self.clone();
            child.send_shutdown(Box::new(move |failed| {
                if failed {
                    me.kill_current("SIGTERM");
                }
            }));
        } else {
            child.kill("SIGTERM");
        }
        done
    }

    /// `this.child?.kill(signal)`.
    fn kill_current(&self, signal: &str) {
        let current = self.0.child.borrow().clone();
        if let Some(current) = current {
            current.child.kill(signal);
        }
    }

    /// Whether the daemon is running or restarting.
    pub fn is_running(&self) -> bool {
        self.0.running.get()
    }

    fn spawn_child(&self) {
        let mut env = self.0.around.process.env();
        env.insert("STRADA_DAEMON".to_owned(), "1".to_owned());
        // The uptime resets the restart counter after a stable run.
        let spawn_time = date_now();
        let me = self.clone();
        let on_exit: ExitListeners = Rc::default();
        let waiters = on_exit.clone();
        let child = self.0.around.process.fork(
            &self.0.entry_point,
            &self.0.args,
            env,
            Rc::new(move |event| match event {
                DaemonChildEvent::Exit { code, signal } => {
                    me.on_child_exit(spawn_time, code, signal);
                    let waiting = std::mem::take(&mut *waiters.borrow_mut());
                    for waiter in waiting {
                        waiter();
                    }
                }
                DaemonChildEvent::Error(message) => {
                    let mut meta = Meta::new();
                    meta.insert("error", message.as_str());
                    error("Child process error", Some(meta));
                }
            }),
        );
        let pid = child
            .pid()
            .map_or(Value::Undefined, |p| Value::Number(f64::from(p)));
        *self.0.child.borrow_mut() = Some(Watched { child, on_exit });
        let mut meta = Meta::new();
        meta.insert("pid", pid);
        info("Child process spawned", Some(meta));
    }

    fn on_child_exit(&self, spawn_time: f64, code: Option<i64>, signal: Option<String>) {
        const STABLE_UPTIME_MS: f64 = 5.0 * 60.0 * 1000.0;
        let mut meta = Meta::new();
        let code_value = code.map_or(Value::Null, |c| Value::Number(c as f64));
        let signal_value = signal.as_deref().map_or(Value::Null, Value::from);
        meta.insert("code", code_value);
        meta.insert("signal", signal_value);
        warn("Child process exited", Some(meta));
        self.0.child.take();
        if !self.0.running.get() {
            return;
        }

        let uptime = date_now() - spawn_time;
        if uptime >= STABLE_UPTIME_MS {
            if self.0.restart_count.get() > 0.0 {
                info(
                    &format!(
                        "Process ran for {}s, resetting restart counter",
                        number::number_to_string(number::round(uptime / 1000.0))
                    ),
                    None,
                );
            }
            self.0.restart_count.set(0.0);
        }

        let restarts = self.0.restart_count.get();
        if restarts >= self.0.max_restarts {
            self.give_up(code, signal);
            return;
        }

        let delay = self.0.base_delay * 2.0_f64.powf(restarts);
        let delay = if delay.is_nan() || self.0.max_delay.is_nan() {
            f64::NAN
        } else {
            delay.min(self.0.max_delay)
        };
        self.0.restart_count.set(restarts + 1.0);
        info(
            &format!(
                "Restarting in {}ms (attempt {}/{})",
                number::number_to_string(delay),
                number::number_to_string(restarts + 1.0),
                number::number_to_string(self.0.max_restarts)
            ),
            None,
        );
        let me = self.clone();
        let timer = set_timeout(delay, move || {
            if me.0.running.get() {
                me.spawn_child();
            }
        });
        *self.0.restart_timer.borrow_mut() = Some(timer);
    }

    /// Says where it can be heard that nothing runs any more: a marker the next boot reports, a
    /// Telegram message when configured, and a failing exit code.
    fn give_up(&self, code: Option<i64>, signal: Option<String>) {
        error(
            &format!(
                "Maximum restart attempts ({}) reached. Daemon stopping.",
                number::number_to_string(self.0.max_restarts)
            ),
            None,
        );
        self.0.running.set(false);
        self.0.around.process.set_exit_code(1);
        let env = self.0.around.process.env();
        let report = SupervisorDeathReport {
            at: sb_js::date::to_iso_string(date_now()).unwrap_or_default(),
            restarts: self.0.restart_count.get(),
            max_restarts: self.0.max_restarts,
            last_exit: LastExit {
                code: code.map(|c| c as f64),
                signal,
            },
            entry_point: self.0.entry_point.clone(),
            log_hint: env
                .get("LOG_FILE")
                .cloned()
                .unwrap_or_else(|| "the daemon log (LOG_FILE)".to_owned()),
        };
        let announced = announce_supervisor_death(
            report.clone(),
            SupervisorDeathOptions {
                marker_path: (self.0.around.marker_path)(),
                telegram: telegram_chat_ids_from_env(&env),
                fetch: self.0.around.fetch.clone(),
                timeout_ms: None,
            },
        );
        announced.react(move |outcome| {
            let mut meta = Meta::new();
            meta.insert("markerWritten", Value::Bool(outcome.marker_written));
            meta.insert(
                "telegramAttempted",
                Value::Number(outcome.telegram_attempted),
            );
            meta.insert(
                "telegramDelivered",
                Value::Number(outcome.telegram_delivered),
            );
            meta.insert("report", describe_supervisor_death(&report).as_str());
            error("Supervisor death announced", Some(meta));
        });
    }

    fn setup_signal_handlers(&self) {
        if self.0.signal_handlers_registered.replace(true) {
            return;
        }
        // `SIGHUP` is not handled: the supervisor survives a closed terminal.
        for signal in ["SIGINT", "SIGTERM"] {
            let me = self.clone();
            self.0.around.process.on_signal(
                signal,
                Rc::new(move || {
                    info(&format!("Daemon received {signal}"), None);
                    let stopped = me.stop();
                    let process = me.0.around.process.clone();
                    drop(start(async move {
                        // It fails only without a logger, and this one was started with one.
                        let _ = stopped.await;
                        process.exit(0);
                    }));
                }),
            );
        }
    }
}
