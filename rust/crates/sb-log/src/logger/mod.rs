//! `utils/logger.ts` over winston 3.19: one JSON line per call to a rotating file, one coloured
//! line to the console, and the newest entries kept in memory. Redaction runs once, before all
//! three.

mod file;
mod format;
mod meta;
mod record;

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use sb_js::date::{self, Zone};
use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString, path};

use crate::runtime_paths::{self, RuntimePathOptions};
pub use meta::{date_value, error_value};

const MAX_LOG_ENTRIES: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
        }
    }
}

/// The place of a configured level among winston's npm levels; an unknown name has none, and
/// then nothing is logged.
fn priority(level: &str) -> Option<u8> {
    ["error", "warn", "info", "http", "verbose", "debug", "silly"]
        .iter()
        .position(|name| *name == level)
        .and_then(|at| u8::try_from(at).ok())
}

/// An entry of the in-memory ring, for the `/api/logs` endpoint.
#[derive(Clone, Debug, PartialEq)]
pub struct LogEntry {
    /// `YYYY-MM-DD HH:mm:ss`, as in the file.
    pub timestamp: String,
    /// When the line was logged, in epoch milliseconds.
    pub timestamp_ms: f64,
    pub level: Level,
    pub message: JsString,
    pub meta: Option<Object>,
}

impl LogEntry {
    /// The object `JSON.stringify` sees.
    pub fn to_value(&self) -> Value {
        let mut entry = Object::new();
        entry.insert("timestamp", self.timestamp.as_str());
        entry.insert("timestampMs", self.timestamp_ms);
        entry.insert("level", self.level.name());
        entry.insert("message", self.message.clone());
        entry.insert(
            "meta",
            self.meta.clone().map_or(Value::Undefined, Value::Object),
        );
        Value::Object(entry)
    }
}

/// Epoch milliseconds.
pub type Clock = Box<dyn Fn() -> f64 + Send + Sync>;

fn system_clock() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}

/// What a logger is made of. [`LoggerConfig::new`] gives the process's clock, zone and stdout.
pub struct LoggerConfig {
    /// `error`, `warn`, `info` or `debug` from the configuration.
    pub level: String,
    /// The log file, resolved.
    pub file: PathBuf,
    pub console: Box<dyn Write + Send>,
    pub clock: Clock,
    pub zone: &'static Zone,
}

impl LoggerConfig {
    pub fn new(level: &str, file: PathBuf) -> Self {
        Self {
            level: level.to_owned(),
            file,
            console: Box::new(io::stdout()),
            clock: Box::new(system_clock),
            zone: date::system_zone().1,
        }
    }
}

#[derive(Debug)]
pub enum LoggerError {
    /// The folder or the file of the log could not be looked at.
    File(io::Error),
}

impl fmt::Display for LoggerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoggerError::File(e) => write!(f, "cannot open the log file: {e}"),
        }
    }
}

impl std::error::Error for LoggerError {}

#[derive(Debug, PartialEq, Eq)]
pub struct NotInitialized;

impl fmt::Display for NotInitialized {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Logger not initialized. Call createLogger() first.")
    }
}

impl std::error::Error for NotInitialized {}

struct Sinks {
    console: Box<dyn Write + Send>,
    file: file::RotatingFile,
    ring: VecDeque<LogEntry>,
}

pub struct Logger {
    priority: Option<u8>,
    clock: Clock,
    zone: &'static Zone,
    sinks: Mutex<Sinks>,
}

impl Logger {
    pub fn new(config: LoggerConfig) -> Result<Self, LoggerError> {
        let file = file::RotatingFile::open(config.file).map_err(LoggerError::File)?;
        Ok(Self {
            priority: priority(&config.level),
            clock: config.clock,
            zone: config.zone,
            sinks: Mutex::new(Sinks {
                console: config.console,
                file,
                ring: VecDeque::new(),
            }),
        })
    }

    /// `isLevelEnabled`.
    pub fn is_enabled(&self, level: Level) -> bool {
        self.priority
            .is_some_and(|configured| priority(level.name()).is_some_and(|p| p <= configured))
    }

    pub fn error(&self, message: impl Into<JsString>, meta: Option<Object>) -> Result<(), JsError> {
        self.log(Level::Error, message, meta)
    }

    pub fn warn(&self, message: impl Into<JsString>, meta: Option<Object>) -> Result<(), JsError> {
        self.log(Level::Warn, message, meta)
    }

    pub fn info(&self, message: impl Into<JsString>, meta: Option<Object>) -> Result<(), JsError> {
        self.log(Level::Info, message, meta)
    }

    pub fn debug(&self, message: impl Into<JsString>, meta: Option<Object>) -> Result<(), JsError> {
        self.log(Level::Debug, message, meta)
    }

    /// `logger.info(message, meta)`; `meta: None` is the call with the message alone. The error
    /// is the `RangeError` redaction throws on multi-megabyte text; nothing is written then.
    /// A sink that cannot be written loses the line and fails nothing.
    pub fn log(
        &self,
        level: Level,
        message: impl Into<JsString>,
        meta: Option<Object>,
    ) -> Result<(), JsError> {
        if !self.is_enabled(level) {
            return Ok(());
        }
        let logged_at = (self.clock)();
        let timestamp = format::timestamp((self.clock)(), self.zone);
        let mut info = record::info(level, message.into(), meta.as_ref());
        info.insert("timestamp", timestamp.as_str());
        record::redact(&mut info)?;

        let console = format::console_line(&info, level)?;
        let line = format::file_line(&info)?;
        let mut sinks = self.sinks.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = sinks
            .console
            .write_all(format!("{console}\n").as_bytes())
            .and_then(|()| sinks.console.flush());
        sinks.file.write(&format!("{line}\n"));

        let entry = record::ring_entry(info, level, timestamp, logged_at)?;
        sinks.ring.push_back(entry);
        if sinks.ring.len() > MAX_LOG_ENTRIES {
            sinks.ring.pop_front();
        }
        Ok(())
    }

    /// `getLogRingBuffer`.
    pub fn ring_buffer(&self) -> Vec<LogEntry> {
        let sinks = self.sinks.lock().unwrap_or_else(PoisonError::into_inner);
        sinks.ring.iter().cloned().collect()
    }
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

/// `createLogger`: the first call makes the process's logger, every later one returns it. A
/// relative `log_file` is under the configuration root.
pub fn create_logger(level: &str, log_file: &str) -> Result<&'static Logger, LoggerError> {
    static MAKING: Mutex<()> = Mutex::new(());
    let _making = MAKING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(logger) = LOGGER.get() {
        return Ok(logger);
    }
    let root = runtime_paths::resolve_runtime_paths(&RuntimePathOptions::default()).config_root;
    let file = path::resolve(&[&root, log_file], || {
        runtime_paths::safe_current_working_directory("/")
    });
    let made = Logger::new(LoggerConfig::new(level, file.into()))?;
    Ok(LOGGER.get_or_init(|| made))
}

/// The process's logger, if one was made.
pub fn logger() -> Option<&'static Logger> {
    LOGGER.get()
}

/// `getLogger`.
pub fn get_logger() -> Result<&'static Logger, NotInitialized> {
    logger().ok_or(NotInitialized)
}

/// What `getLoggerSafe` returns: the logger, or calls that do nothing.
#[derive(Clone, Copy)]
pub struct SafeLogger(Option<&'static Logger>);

impl SafeLogger {
    pub fn get(self) -> Option<&'static Logger> {
        self.0
    }

    pub fn log(
        self,
        level: Level,
        message: impl Into<JsString>,
        meta: Option<Object>,
    ) -> Result<(), JsError> {
        self.0.map_or(Ok(()), |l| l.log(level, message, meta))
    }

    pub fn error(self, message: impl Into<JsString>, meta: Option<Object>) -> Result<(), JsError> {
        self.log(Level::Error, message, meta)
    }

    pub fn warn(self, message: impl Into<JsString>, meta: Option<Object>) -> Result<(), JsError> {
        self.log(Level::Warn, message, meta)
    }

    pub fn info(self, message: impl Into<JsString>, meta: Option<Object>) -> Result<(), JsError> {
        self.log(Level::Info, message, meta)
    }

    pub fn debug(self, message: impl Into<JsString>, meta: Option<Object>) -> Result<(), JsError> {
        self.log(Level::Debug, message, meta)
    }
}

/// `getLoggerSafe`.
pub fn get_logger_safe() -> SafeLogger {
    SafeLogger(logger())
}

/// `getLogRingBuffer` of the process's logger.
pub fn get_log_ring_buffer() -> Vec<LogEntry> {
    logger().map(Logger::ring_buffer).unwrap_or_default()
}

/// Logs with the process's logger, if there is one and it takes the level; the values of the
/// meta are not evaluated otherwise. `log!(Warn, "text", "chatId" => id)`.
#[macro_export]
macro_rules! log {
    ($level:ident, $message:expr $(,)?) => {
        if let Some(logger) = $crate::logger() {
            // A log call never fails its caller.
            let _ = logger.log($crate::Level::$level, $message, None);
        }
    };
    ($level:ident, $message:expr, $($key:expr => $value:expr),+ $(,)?) => {
        if let Some(logger) = $crate::logger() {
            if logger.is_enabled($crate::Level::$level) {
                let meta = [$(($key, $crate::logger::MetaValue::from($value))),+]
                    .into_iter()
                    .collect();
                let _ = logger.log($crate::Level::$level, $message, Some(meta));
            }
        }
    };
}

/// The value type of a meta entry, so that the macro needs no other import.
pub type MetaValue = Value;
