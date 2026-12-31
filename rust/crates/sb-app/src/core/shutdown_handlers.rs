//! Process-level shutdown wiring for the runtime (`core/shutdown-handlers.ts`).
//!
//! - SIGTERM / SIGINT / SIGHUP: graceful shutdown; the same kind of request a second time
//!   forces an exit.
//! - `uncaughtException`: full graceful shutdown.
//! - `unhandledRejection`: log and go on, with a storm guard as the backstop.
//! - A supervisor's IPC shutdown message: the graceful path where a signal from the parent ends
//!   the process at once.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_instance::core::shutdown_exit_code::shutdown_exit_code;
use sb_js::json::{Value, parse};
use sb_log::logger::{Meta, MetaValue, get_logger};
use sb_log::secret_patterns::sanitize_secrets_quiet;
use sb_rt::{Task, date_now, start, yield_now};

use crate::gateway::daemon::SHUTDOWN_IPC_MESSAGE;

/// What a process event carries.
#[derive(Clone, Debug)]
pub enum ProcEvent {
    /// A signal: nothing but its name, which is the event's.
    Signal,
    /// An IPC message of the parent.
    Message(Value),
    /// What was thrown or rejected.
    Failure(Failure),
}

/// A value a promise or a listener failed with.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// An `Error`.
    Error {
        message: String,
        stack: Option<String>,
    },
    /// Anything else, as `String(value)` renders it.
    Other(String),
}

impl Failure {
    /// `error.stack ?? error.message`, or `String(error)`.
    fn full_text(&self) -> String {
        match self {
            Self::Error { message, stack } => stack.clone().unwrap_or_else(|| message.clone()),
            Self::Other(text) => text.clone(),
        }
    }
}

pub type ProcListener = Rc<dyn Fn(ProcEvent)>;

/// The slice of `process` the handlers use.
pub trait ShutdownProcess {
    fn on(&self, event: &'static str, listener: ProcListener);
    fn exit(&self, code: i32);
}

/// Where rejections and exceptions are reported.
pub trait ShutdownLog {
    fn error(&self, message: &str, meta: Option<Meta>);
}

/// Console for the operator-facing progress lines (`console.log` / `console.error`).
pub trait ShutdownOut {
    fn log(&self, line: &str);
    /// The arguments of `console.error`: the line, and what follows it on the same line.
    fn error(&self, line: &str);
}

/// `console`.
pub struct StdConsole;

impl ShutdownOut for StdConsole {
    fn log(&self, line: &str) {
        print_line(&mut std::io::stdout(), line);
    }

    fn error(&self, line: &str) {
        print_line(&mut std::io::stderr(), line);
    }
}

fn print_line(stream: &mut dyn std::io::Write, line: &str) {
    let _ = stream.write_all(format!("{line}\n").as_bytes());
    let _ = stream.flush();
}

pub type ShutdownStep = Rc<dyn Fn() -> Task<Result<(), Failure>>>;

pub struct ShutdownHandlerOptions {
    pub shutdown: ShutdownStep,
    /// Runs after `shutdown` succeeds (lock release); failures are ignored.
    pub after_shutdown: Option<ShutdownStep>,
    pub proc: Rc<dyn ShutdownProcess>,
    /// Where rejections and exceptions are reported; the redacting app logger by default.
    pub log: Option<Rc<dyn ShutdownLog>>,
    pub out: Rc<dyn ShutdownOut>,
}

const SIGNALS: [&str; 4] = ["SIGTERM", "SIGINT", "SIGHUP", "supervisor-shutdown"];
const REJECTION_WINDOW_MS: f64 = 60_000.0;
const MAX_REJECTIONS_PER_WINDOW: usize = 20;

/// Whether an IPC message asks for a graceful shutdown.
pub fn is_shutdown_ipc_message(message: &Value) -> bool {
    let wanted = parse(SHUTDOWN_IPC_MESSAGE)
        .ok()
        .and_then(|v| v.get("type").cloned());
    wanted.is_some() && message.get("type") == wanted.as_ref()
}

fn sanitized(text: &str) -> String {
    sanitize_secrets_quiet(text)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

fn describe_failure(reason: &Failure) -> Meta {
    let mut meta = Meta::new();
    match reason {
        Failure::Error { message, stack } => {
            meta.insert("error", Value::from(sanitized(message).as_str()));
            if let Some(stack) = stack.as_deref().filter(|s| !s.is_empty()) {
                meta.insert("stack", Value::from(sanitized(stack).as_str()));
            }
        }
        Failure::Other(text) => {
            meta.insert("error", Value::from(sanitized(text).as_str()));
        }
    }
    meta
}

/// `util.inspect` of the failure record, for the console before there is a logger.
fn inspected(meta: &Meta) -> String {
    let members: Vec<String> = meta
        .iter()
        .filter_map(|(key, value)| match value {
            MetaValue::Data(Value::String(text)) => Some(format!(
                "{}: {}",
                key.to_string_lossy(),
                sb_js::inspect_js(text)
            )),
            _ => None,
        })
        .collect();
    format!("{{ {} }}", members.join(", "))
}

struct Handlers {
    options: ShutdownHandlerOptions,
    is_shutting_down: Cell<bool>,
    recent_rejections: RefCell<Vec<f64>>,
}

impl Handlers {
    fn log_error(&self, message: &str, meta: Meta) {
        if let Some(log) = &self.options.log {
            log.error(message, Some(meta));
        } else if let Ok(logger) = get_logger() {
            let _ = logger.error(message, Some(meta));
        } else {
            self.options
                .out
                .error(&format!("{message} {}", inspected(&meta)));
        }
    }

    /// Runs as far as the original's first await before it answers.
    fn handle_shutdown(self: &Rc<Self>, reason: &'static str) {
        if self.is_shutting_down.get() {
            // Only a repeated stop request forces the exit.
            if SIGNALS.contains(&reason) {
                self.options.out.log("Force shutdown...");
                self.options.proc.exit(1);
            }
            return;
        }
        self.is_shutting_down.set(true);

        self.options
            .out
            .log(&format!("\nReceived {reason}, shutting down gracefully..."));

        let this = self.clone();
        let stopping = (self.options.shutdown)();
        drop(start(async move {
            if let Err(error) = stopping.await {
                this.options.out.error(&format!(
                    "Error during shutdown: {}",
                    sanitized(&error.full_text())
                ));
                this.options.proc.exit(1);
                return;
            }
            // Lock cleanup is best-effort; a stale lock self-heals on next start.
            match &this.options.after_shutdown {
                Some(after) => drop(after().await),
                None => yield_now().await,
            }
            this.options.out.log("Shutdown complete.");
            // A crash is a crash however clean the cleanup was.
            this.options.proc.exit(shutdown_exit_code(reason, true));
        }));
    }

    fn uncaught_exception(self: &Rc<Self>, error: &Failure) {
        self.log_error(
            if self.is_shutting_down.get() {
                "Uncaught exception during shutdown"
            } else {
                "Uncaught exception"
            },
            describe_failure(error),
        );
        self.handle_shutdown("uncaughtException");
    }

    fn unhandled_rejection(self: &Rc<Self>, reason: &Failure) {
        if self.is_shutting_down.get() {
            self.log_error(
                "Unhandled rejection during shutdown",
                describe_failure(reason),
            );
            return;
        }
        let now = date_now();
        let count = {
            let mut recent = self.recent_rejections.borrow_mut();
            recent.retain(|at| now - at < REJECTION_WINDOW_MS);
            recent.push(now);
            recent.len()
        };
        self.log_error(
            &format!(
                "Unhandled rejection ({count} in the last {}s)",
                REJECTION_WINDOW_MS / 1000.0
            ),
            describe_failure(reason),
        );
        if count >= MAX_REJECTIONS_PER_WINDOW {
            self.options
                .out
                .error("Unhandled-rejection storm detected — shutting down before the log floods.");
            self.handle_shutdown("unhandled-rejection-storm");
        }
    }
}

pub fn setup_shutdown_handlers(options: ShutdownHandlerOptions) {
    let proc = options.proc.clone();
    let handlers = Rc::new(Handlers {
        options,
        is_shutting_down: Cell::new(false),
        recent_rejections: RefCell::default(),
    });

    for signal in ["SIGTERM", "SIGINT", "SIGHUP"] {
        let handlers = handlers.clone();
        proc.on(signal, Rc::new(move |_| handlers.handle_shutdown(signal)));
    }
    let heard = handlers.clone();
    proc.on(
        "message",
        Rc::new(move |event| {
            if let ProcEvent::Message(message) = event
                && is_shutdown_ipc_message(&message)
            {
                heard.handle_shutdown("supervisor-shutdown");
            }
        }),
    );

    let heard = handlers.clone();
    proc.on(
        "uncaughtException",
        Rc::new(move |event| {
            if let ProcEvent::Failure(failure) = event {
                heard.uncaught_exception(&failure);
            }
        }),
    );

    proc.on(
        "unhandledRejection",
        Rc::new(move |event| {
            if let ProcEvent::Failure(failure) = event {
                handlers.unhandled_rejection(&failure);
            }
        }),
    );
}

pub mod system;
