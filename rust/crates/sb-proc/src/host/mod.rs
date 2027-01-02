//! What the four files take from Node and the machine: `spawn`, `process.kill`, `process.env`,
//! the platform, the clock. [`Host`] is the seam a test stands in for.

mod decoder;
mod exec_file;
mod system;
mod win_path;
#[cfg(any(windows, test))]
mod win_spawn;
#[cfg(windows)]
mod windows;

use std::rc::Rc;

use sb_js::JsString;

pub use decoder::Utf8Decoder;
pub use exec_file::{
    ErrorCode, ExecError, ExecFileOptions, exec_file, exec_file_buffered, exec_file_shell,
};
#[cfg(windows)]
pub use sb_log::win_program::std_command;
pub use system::SystemHost;
pub use win_path::{win32_dirname, win32_join};
/// The variables libuv gives a child on Windows.
#[cfg(windows)]
pub use win_spawn::program_env;

/// An error of Node's, with its message.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProcError {
    /// `ERR_INVALID_ARG_VALUE`, a `TypeError`.
    #[error("{0}")]
    InvalidArgValue(String),
    /// `ERR_OUT_OF_RANGE`, a `RangeError`.
    #[error("{0}")]
    OutOfRange(String),
    /// A `TypeError` of the language, which has no code.
    #[error("{0}")]
    Type(String),
    /// A system error: `spawn git ENOENT`.
    #[error("{message}")]
    System { message: String, code: String },
    /// What a callback of the caller threw.
    #[error("{0}")]
    Thrown(String),
}

impl ProcError {
    /// `error.name`.
    pub fn name(&self) -> &'static str {
        match self {
            ProcError::InvalidArgValue(_) | ProcError::Type(_) => "TypeError",
            ProcError::OutOfRange(_) => "RangeError",
            _ => "Error",
        }
    }

    /// `error.code`.
    pub fn code(&self) -> Option<&str> {
        match self {
            ProcError::InvalidArgValue(_) => Some("ERR_INVALID_ARG_VALUE"),
            ProcError::OutOfRange(_) => Some("ERR_OUT_OF_RANGE"),
            ProcError::System { code, .. } => Some(code),
            ProcError::Type(_) | ProcError::Thrown(_) => None,
        }
    }
}

/// How a child ended: an exit code, or the name of the signal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExitStatus {
    /// Windows' codes are unsigned: a crash is `3221225477`.
    pub code: Option<i64>,
    pub signal: Option<String>,
}

/// What a child and its pipes report. `Close` follows the exit and the end of both pipes.
#[derive(Clone, Debug)]
pub enum ChildEvent {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    /// The pipe reached its end by itself (not destroyed here).
    StdoutEnd,
    StderrEnd,
    Exit(ExitStatus),
    Close(ExitStatus),
    Error(ProcError),
}

/// Who hears a child. Never called inside [`Host::spawn`], but inside [`Child::kill`].
pub type Listener = Rc<dyn Fn(ChildEvent)>;

pub trait Child {
    /// `None` when the spawn failed.
    fn pid(&self) -> Option<i32>;
    /// `child.kill(signal)`: false once the child has been reaped. A signal the system refuses
    /// is a [`ChildEvent::Error`] before this returns.
    fn kill(&self, signal: &str) -> bool;
    /// False when `child.stdout` and `child.stderr` are `undefined`: the process had no room
    /// for their descriptors.
    fn has_output(&self) -> bool {
        true
    }
    /// `child.stdout.destroy()` and `child.stderr.destroy()`: nothing more is delivered from
    /// them, and a writer gets a broken pipe.
    fn destroy_output(&self) {}
    /// Nothing takes the output: only what a stream holds in advance is read before the exit.
    fn leave_output(&self) {}
    /// Nothing takes `child.stderr`, as [`leave_output`](Child::leave_output) says of both.
    fn leave_stderr(&self) {}
}

/// Which of the standard streams are pipes; the others are `/dev/null`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stdio {
    /// `"ignore"`.
    Ignore,
    /// `["ignore", "pipe", "pipe"]`.
    Output,
    /// `"pipe"`: stdin too, open until the child exits.
    All,
}

/// What reaches `spawn`, after Node's own reading of the options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnSpec {
    pub file: String,
    pub args: Vec<String>,
    /// `None`: the parent's.
    pub cwd: Option<String>,
    /// `None`: the parent's, untouched.
    pub env: Option<Vec<(String, String)>>,
    pub detached: bool,
    pub windows_hide: bool,
    /// `windowsVerbatimArguments`: the arguments are joined as they are.
    pub verbatim: bool,
    pub stdio: Stdio,
}

pub trait Host {
    /// `process.platform`.
    fn platform(&self) -> String;
    /// `process.env`.
    fn env(&self) -> Vec<(String, String)>;
    /// `process.execPath`.
    fn exec_path(&self) -> String;
    /// `fs.existsSync`.
    fn exists(&self, path: &str) -> bool;
    /// `Date.now()`.
    fn now(&self) -> f64;
    /// The system call of `spawn`. An `Err` is what Node throws; a failure it reports on the
    /// child instead arrives as [`ChildEvent::Error`] then [`ChildEvent::Close`].
    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError>;
    /// `process.kill(pid, signal)`; false where it throws.
    fn kill(&self, pid: f64, signal: &str) -> bool;
}

/// The entries of an object in JavaScript's order: array indexes ascending, then as set.
pub fn object_order<V>(entries: &[(String, V)]) -> Vec<(&String, &V)> {
    let index = |key: &str| {
        key.parse::<u32>()
            .ok()
            .filter(|n| *n != u32::MAX && n.to_string() == key)
    };
    let mut ordered: Vec<(&String, &V)> = entries.iter().map(|(k, v)| (k, v)).collect();
    ordered.sort_by_key(|(key, _)| index(key).map_or(u64::from(u32::MAX), u64::from));
    ordered
}

/// `ERR_INVALID_ARG_VALUE`, its value as `util.inspect` shows it.
fn invalid_value(name: &str, reason: &str, value: &JsString) -> ProcError {
    let mut shown = sb_js::inspect_js(value);
    if sb_js::len16(&shown) > 128 {
        shown = format!("{}...", sb_js::slice16(&shown, 0, Some(128)));
    }
    let kind = if name.contains('.') {
        "property"
    } else {
        "argument"
    };
    ProcError::InvalidArgValue(format!("The {kind} '{name}' {reason}. Received {shown}"))
}

fn no_nul(name: &str, value: &str) -> Result<(), ProcError> {
    if value.contains('\0') {
        return Err(null_byte(name, &value.into()));
    }
    Ok(())
}

fn null_byte(name: &str, value: &JsString) -> ProcError {
    invalid_value(name, "must be a string without null bytes", value)
}

/// What `spawn` says of the first of `args` with a NUL in it. The arguments of a spawn are text:
/// only here are the lone surrogates of a refused one still there to be quoted.
pub fn refused_argument(args: &[JsString]) -> Option<ProcError> {
    let (i, arg) = args
        .iter()
        .enumerate()
        .find(|(_, arg)| arg.units().contains(&0))?;
    Some(null_byte(&format!("args[{i}]"), arg))
}

/// `options.env`.
#[derive(Clone, Debug)]
pub enum ChildEnv {
    /// `undefined`: the parent's.
    Inherit,
    /// `process.env`: the parent's names in the order they stand there, a doubled one once.
    ProcessEnv,
    /// An object; a `None` value is `undefined`.
    Object(Vec<(String, Option<String>)>),
}

/// The options of one `spawn` call.
#[derive(Clone, Debug)]
pub struct SpawnOptions {
    pub cwd: Option<String>,
    pub env: ChildEnv,
    pub detached: bool,
    pub windows_hide: bool,
    pub stdio: Stdio,
}

/// The `KEY=value` pairs Node makes of `options.env`.
fn env_pairs(host: &dyn Host, env: &ChildEnv) -> Result<Option<Vec<(String, String)>>, ProcError> {
    let mut env = match env {
        ChildEnv::Inherit => return Ok(None),
        ChildEnv::ProcessEnv => host.env().into_iter().map(|(k, v)| (k, Some(v))).collect(),
        ChildEnv::Object(env) => object_order(env)
            .into_iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<Vec<_>>(),
    };
    // Coverage always propagates.
    if let Some((key, value)) = host
        .env()
        .into_iter()
        .find(|(key, value)| key == "NODE_V8_COVERAGE" && !value.is_empty())
        && !env.iter().any(|(own, _)| *own == key)
    {
        env.push((key, Some(value)));
    }
    if host.platform() == "win32" {
        // Names are case-insensitive there: the first in sorted order stays.
        env.sort_by(|a, b| sb_js::cmp16(&a.0, &b.0));
        let mut seen = std::collections::HashSet::new();
        env.retain(|(key, _)| seen.insert(sb_js::to_upper_case(key)));
    }
    let mut pairs = Vec::new();
    for (key, value) in env {
        if let Some(value) = value {
            let name = format!("options.env['{key}']");
            no_nul(&name, &key)?;
            no_nul(&name, &value)?;
            pairs.push((key, value));
        }
    }
    Ok(Some(pairs))
}

/// Node's `spawn`: its argument checks, then the system call.
pub fn spawn(
    host: &dyn Host,
    command: &str,
    args: &[String],
    options: SpawnOptions,
    listener: Listener,
) -> Result<Rc<dyn Child>, ProcError> {
    spawn_as(host, command, args, options, false, listener)
}

/// [`spawn`] with `windowsVerbatimArguments`, which `shell: true` sets on Windows.
///
/// # Errors
///
/// As [`spawn`].
pub fn spawn_verbatim(
    host: &dyn Host,
    command: &str,
    args: &[String],
    options: SpawnOptions,
    listener: Listener,
) -> Result<Rc<dyn Child>, ProcError> {
    spawn_as(host, command, args, options, true, listener)
}

fn spawn_as(
    host: &dyn Host,
    command: &str,
    args: &[String],
    options: SpawnOptions,
    verbatim: bool,
    listener: Listener,
) -> Result<Rc<dyn Child>, ProcError> {
    no_nul("file", command)?;
    if command.is_empty() {
        return Err(invalid_value("file", "cannot be empty", &command.into()));
    }
    for (i, arg) in args.iter().enumerate() {
        no_nul(&format!("args[{i}]"), arg)?;
    }
    if let Some(cwd) = &options.cwd
        && cwd.contains('\0')
    {
        return Err(invalid_value(
            "options.cwd",
            "must be a string, Uint8Array, or URL without null bytes",
            &cwd.as_str().into(),
        ));
    }
    let env = env_pairs(host, &options.env)?;
    host.spawn(
        SpawnSpec {
            file: command.to_owned(),
            args: args.to_vec(),
            cwd: options.cwd.filter(|cwd| !cwd.is_empty()),
            env,
            detached: options.detached,
            windows_hide: options.windows_hide,
            verbatim,
            stdio: options.stdio,
        },
        listener,
    )
}
