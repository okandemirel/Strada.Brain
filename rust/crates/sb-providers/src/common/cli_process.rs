//! `spawnSync` and `spawn` of `node:child_process`, as far as the CLI logins call them: the seams
//! the originals take as `spawnSyncFn` and `spawnFn`, and the machine behind them.

use std::io::Read;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use sb_contracts::AppError;
use sb_log::node_fs;
use sb_log::runtime_paths::Env;
use sb_proc::host::SystemHost;
use sb_proc::host::{ChildEnv, ChildEvent, Host, SpawnOptions, spawn};

/// `process.platform`.
pub fn process_platform() -> String {
    SystemHost::default().platform()
}

/// `process.env`.
pub fn process_env() -> Env {
    let mut env = Env::new();
    for (key, value) in std::env::vars_os() {
        env.entry(key.to_string_lossy().into_owned())
            .or_insert_with(|| value.to_string_lossy().into_owned());
    }
    env
}

/// `options.stdio` of a `spawnSync`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncStdio {
    /// `"ignore"`.
    Ignore,
    /// `["ignore", "pipe", "pipe"]`.
    Output,
    /// Not given.
    Pipe,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SyncOptions {
    pub stdio: SyncStdio,
    /// `encoding: "utf8"`.
    pub utf8: bool,
    pub shell: Option<bool>,
    /// Milliseconds.
    pub timeout: f64,
}

/// `result.error`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncError {
    pub code: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncResult {
    /// `None` for `null`.
    pub status: Option<i32>,
    /// `None` when nothing was captured.
    pub stdout: Option<String>,
    pub error: Option<SyncError>,
}

/// `spawnSync`. An `Err` is what the call throws.
pub trait SpawnSync {
    fn spawn_sync(
        &self,
        command: &str,
        args: &[&str],
        options: SyncOptions,
    ) -> Result<SyncResult, AppError>;
}

/// `maxBuffer`.
const MAX_BUFFER: u64 = 1024 * 1024;

/// The machine's `spawnSync`.
pub struct SystemSpawnSync;

/// Node's `shell: true`: `/bin/sh -c "command args"`, `cmd.exe /d /s /c` on Windows.
fn invocation(command: &str, args: &[&str], shell: bool) -> (String, Vec<String>) {
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    if !shell {
        return (command.to_owned(), args);
    }
    if cfg!(windows) {
        let comspec = std::env::var("comspec").unwrap_or_else(|_| "cmd.exe".to_owned());
        let mut shelled = vec!["/d".to_owned(), "/s".to_owned(), "/c".to_owned()];
        shelled.push(command.to_owned());
        shelled.extend(args);
        return (comspec, shelled);
    }
    let mut line = command.to_owned();
    for arg in &args {
        line.push(' ');
        line.push_str(arg);
    }
    ("/bin/sh".to_owned(), vec!["-c".to_owned(), line])
}

fn sync_failure(file: &str, code: &str) -> SyncError {
    SyncError {
        code: Some(code.to_owned()),
        message: format!("spawnSync {file} {code}"),
    }
}

impl SpawnSync for SystemSpawnSync {
    fn spawn_sync(
        &self,
        command: &str,
        args: &[&str],
        options: SyncOptions,
    ) -> Result<SyncResult, AppError> {
        let (file, args) = invocation(command, args, options.shell == Some(true));
        let mut child = Command::new(&file);
        child.args(&args);
        let piped = options.stdio != SyncStdio::Ignore;
        let out = || if piped { Stdio::piped() } else { Stdio::null() };
        child.stdin(Stdio::null()).stdout(out()).stderr(out());
        let mut child = match child.spawn() {
            Ok(child) => child,
            Err(error) => {
                let reason = node_fs::reason(&error);
                let code = reason.split(':').next().unwrap_or("UNKNOWN");
                return Ok(SyncResult {
                    error: Some(sync_failure(&file, code)),
                    ..SyncResult::default()
                });
            }
        };
        // Drained on threads of their own, so that a talkative child never waits for us.
        let drain = |pipe: Option<Box<dyn Read + Send>>| {
            let pipe = pipe?;
            let (sent, heard) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = pipe.take(MAX_BUFFER + 1).read_to_end(&mut bytes);
                let _ = sent.send(bytes);
            });
            Some(heard)
        };
        let boxed = |pipe| Box::new(pipe) as Box<dyn Read + Send>;
        let stdout = drain(child.stdout.take().map(boxed));
        let stderr = drain(
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        );
        let started = Instant::now();
        let deadline = Duration::from_millis(sb_js::number::round(options.timeout) as u64);
        let mut failure = None;
        let mut captured = Vec::new();
        let (mut out_done, mut err_done) = (stdout.is_none(), stderr.is_none());
        let status = loop {
            let status = child.try_wait().ok().flatten();
            if let Some(heard) = &stdout
                && !out_done
                && let Ok(bytes) = heard.try_recv()
            {
                captured = bytes;
                out_done = true;
            }
            if let Some(heard) = &stderr
                && !err_done
                && let Ok(bytes) = heard.try_recv()
            {
                err_done = true;
                if bytes.len() as u64 > MAX_BUFFER {
                    failure.get_or_insert_with(|| sync_failure(&file, "ENOBUFS"));
                }
            }
            if captured.len() as u64 > MAX_BUFFER {
                failure.get_or_insert_with(|| sync_failure(&file, "ENOBUFS"));
            }
            // The call ends when the child has exited and nothing holds its pipes open.
            if let Some(status) = status
                && (failure.is_some() || (out_done && err_done))
            {
                break status.code();
            }
            let late = options.timeout > 0.0 && started.elapsed() >= deadline;
            if late || failure.is_some() {
                if late {
                    failure.get_or_insert_with(|| sync_failure(&file, "ETIMEDOUT"));
                }
                if status.is_none() {
                    SystemHost::default().kill(f64::from(child.id()), "SIGTERM");
                }
                break child.wait().ok().and_then(|s| s.code());
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        Ok(SyncResult {
            status,
            stdout: piped.then(|| String::from_utf8_lossy(&captured).into_owned()),
            error: failure,
        })
    }
}

/// `child.stdout` or `child.stderr`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputStream {
    Stdout,
    Stderr,
}

/// What a login child says. Never said inside [`LoginSpawn::spawn`].
pub enum LoginEvent {
    Data(OutputStream, Vec<u8>),
    /// The message of the `error` event.
    Error(String),
    /// The code of the `exit` event; `None` for a signal.
    Exit(Option<i32>),
}

pub type LoginListener = Rc<dyn Fn(LoginEvent)>;

/// The options of a login's `spawn`; `stdio` is always `["ignore", "pipe", "pipe"]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoginSpawnOptions {
    pub detached: bool,
    pub shell: bool,
}

pub trait LoginChild {
    /// `child.stdout?.removeAllListeners("data")`.
    fn remove_data_listeners(&self, stream: OutputStream);
    /// `child.unref()`.
    fn unref(&self);
}

/// `spawn`. An `Err` is what the call throws.
pub trait LoginSpawn {
    fn spawn(
        &self,
        command: &str,
        args: &[&str],
        options: LoginSpawnOptions,
        listener: LoginListener,
    ) -> Result<Rc<dyn LoginChild>, AppError>;
}

/// The machine's `spawn`.
pub struct SystemLoginSpawn;

/// Nothing to do: the login stops listening by itself, and the pipes are read either way.
struct SystemLoginChild;

impl LoginChild for SystemLoginChild {
    fn remove_data_listeners(&self, _stream: OutputStream) {}
    fn unref(&self) {}
}

impl LoginSpawn for SystemLoginSpawn {
    fn spawn(
        &self,
        command: &str,
        args: &[&str],
        options: LoginSpawnOptions,
        listener: LoginListener,
    ) -> Result<Rc<dyn LoginChild>, AppError> {
        let (file, args) = invocation(command, args, options.shell);
        spawn(
            &SystemHost::default(),
            &file,
            &args,
            SpawnOptions {
                cwd: None,
                env: ChildEnv::Inherit,
                detached: options.detached,
                windows_hide: false,
                stdio: sb_proc::host::Stdio::Output,
            },
            Rc::new(move |event| match event {
                ChildEvent::Stdout(chunk) => {
                    listener(LoginEvent::Data(OutputStream::Stdout, chunk))
                }
                ChildEvent::Stderr(chunk) => {
                    listener(LoginEvent::Data(OutputStream::Stderr, chunk))
                }
                ChildEvent::Error(error) => listener(LoginEvent::Error(error.to_string())),
                ChildEvent::Exit(status) => listener(LoginEvent::Exit(status.code)),
                ChildEvent::StdoutEnd | ChildEvent::StderrEnd | ChildEvent::Close(_) => {}
            }),
        )
        .map_err(|e| AppError::new(e.to_string()))?;
        Ok(Rc::new(SystemLoginChild))
    }
}
