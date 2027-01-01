//! `spawnSync` and `spawn` of `node:child_process`, as far as the CLI logins call them: the seams
//! the originals take as `spawnSyncFn` and `spawnFn`, and the machine behind them.

use std::io::{self, Read};
#[cfg(unix)]
use std::net::Shutdown;
#[cfg(unix)]
use std::os::{fd::OwnedFd, unix::net::UnixStream};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::time::{Duration, Instant};

use sb_contracts::AppError;
use sb_log::node_fs;
use sb_log::runtime_paths::Env;
use sb_proc::host::SystemHost;
use sb_proc::host::{ChildEnv, ChildEvent, Host, SpawnOptions, spawn, spawn_verbatim};

/// `process.platform`.
pub fn process_platform() -> String {
    SystemHost::default().platform()
}

/// `process.env`.
pub fn process_env() -> Env {
    let mut env = Env::new();
    for (key, value) in sb_log::runtime_paths::env_vars() {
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
const MAX_BUFFER: usize = 1024 * 1024;

/// The machine's `spawnSync`.
pub struct SystemSpawnSync;

/// Node's `shell: true`: `/bin/sh -c "command args"`, and [`windows_shell`] on Windows. Also
/// whether the arguments go to Windows as they are written (`windowsVerbatimArguments`).
fn invocation(command: &str, args: &[&str], shell: bool) -> (String, Vec<String>, bool) {
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    if !shell {
        return (command.to_owned(), args, false);
    }
    let mut line = command.to_owned();
    for arg in &args {
        line.push(' ');
        line.push_str(arg);
    }
    if cfg!(windows) {
        return windows_shell(sb_log::runtime_paths::env_var("comspec").as_deref(), line);
    }
    ("/bin/sh".to_owned(), vec!["-c".to_owned(), line], false)
}

/// `env.comspec || 'cmd.exe'`: `/d /s /c` and the arguments as written only where that is `cmd`,
/// `-c` for any other shell.
fn windows_shell(comspec: Option<&str>, line: String) -> (String, Vec<String>, bool) {
    let comspec = comspec.filter(|c| !c.is_empty()).unwrap_or("cmd.exe");
    // `/^(?:.*\\)?cmd(?:\.exe)?$/i`
    let name = comspec.rsplit('\\').next().unwrap_or_default();
    let cmd = ["cmd", "cmd.exe"]
        .iter()
        .any(|known| name.eq_ignore_ascii_case(known));
    let shelled = if cmd {
        vec![
            "/d".to_owned(),
            "/s".to_owned(),
            "/c".to_owned(),
            format!("\"{line}\""),
        ]
    } else {
        vec!["-c".to_owned(), line]
    };
    (comspec.to_owned(), shelled, cmd)
}

fn sync_failure(file: &str, code: &str) -> SyncError {
    SyncError {
        code: Some(code.to_owned()),
        message: format!("spawnSync {file} {code}"),
    }
}

/// One captured stream: read on a thread of its own, so that a talkative child never waits for us.
struct Capture {
    heard: Receiver<Vec<u8>>,
    bytes: Vec<u8>,
    ended: bool,
    #[cfg(unix)]
    end: Option<UnixStream>,
}

impl Capture {
    /// The capture, and what the child writes into.
    #[cfg(unix)]
    fn open() -> io::Result<(Self, Stdio)> {
        let (end, theirs) = UnixStream::pair()?;
        let capture = Self {
            heard: drain(end.try_clone()?),
            bytes: Vec::new(),
            ended: false,
            end: Some(end),
        };
        Ok((capture, OwnedFd::from(theirs).into()))
    }

    #[cfg(not(unix))]
    fn open() -> io::Result<(Self, Stdio)> {
        let (end, theirs) = io::pipe()?;
        let capture = Self {
            heard: drain(end),
            bytes: Vec::new(),
            ended: false,
        };
        Ok((capture, theirs.into()))
    }

    fn is_over(&self) -> bool {
        self.bytes.len() > MAX_BUFFER
    }

    /// Takes in what has arrived.
    fn hear(&mut self) {
        while !self.ended && !self.is_over() {
            match self.heard.try_recv() {
                Ok(chunk) => self.bytes.extend(chunk),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.ended = true,
            }
        }
    }

    /// Nothing more is read: who still writes gets a broken pipe.
    fn close(&mut self) {
        self.ended = true;
        #[cfg(unix)]
        if let Some(end) = self.end.take() {
            let _ = end.shutdown(Shutdown::Both);
            // On macOS a shut down end still takes what is written; only a closed one refuses
            // it. The reader has the other copy, and lets go of it before its channel.
            while self.heard.recv().is_ok() {}
        }
    }
}

fn drain(mut pipe: impl Read + Send + 'static) -> Receiver<Vec<u8>> {
    // One chunk waits: a child that prints without end is held until it is stopped.
    let (sent, heard) = sync_channel(1);
    std::thread::spawn(move || {
        let mut buffer = [0; 65536];
        while let Ok(n) = pipe.read(&mut buffer)
            && let Some(chunk) = buffer.get(..n).filter(|chunk| !chunk.is_empty())
            && sent.send(chunk.to_vec()).is_ok()
        {}
        drop(pipe);
        drop(sent);
    });
    heard
}

/// The child, and its stdout and stderr when they are captured.
fn launch(
    file: &str,
    args: &[String],
    verbatim: bool,
    piped: bool,
) -> io::Result<(Child, Vec<Capture>)> {
    let mut command = Command::new(file);
    sb_log::runtime_paths::apply_env(&mut command);
    command.stdin(Stdio::null());
    #[cfg(windows)]
    if verbatim {
        for arg in args {
            std::os::windows::process::CommandExt::raw_arg(&mut command, arg);
        }
    } else {
        command.args(args);
    }
    #[cfg(not(windows))]
    {
        let _ = verbatim;
        command.args(args);
    }
    // Named, `PATH` makes the standard library run the program by `execvp`, as libuv does: a
    // script without a `#!` line is then run by `sh`.
    #[cfg(target_os = "linux")]
    match sb_log::runtime_paths::env_var_os("PATH") {
        Some(path) => command.env("PATH", path),
        None => command.env_remove("PATH"),
    };
    let mut captures = Vec::new();
    if piped {
        let (stdout, theirs) = Capture::open()?;
        command.stdout(theirs);
        let (stderr, theirs) = Capture::open()?;
        command.stderr(theirs);
        captures = vec![stdout, stderr];
    } else {
        command.stdout(Stdio::null()).stderr(Stdio::null());
    }
    // `command` holds the child's ends of the pipes, and goes with this call.
    Ok((command.spawn()?, captures))
}

impl SpawnSync for SystemSpawnSync {
    fn spawn_sync(
        &self,
        command: &str,
        args: &[&str],
        options: SyncOptions,
    ) -> Result<SyncResult, AppError> {
        let shell = options.shell == Some(true);
        let (file, args, verbatim) = invocation(command, args, shell);
        let piped = options.stdio != SyncStdio::Ignore;
        let (mut child, mut captures) = match launch(&file, &args, verbatim, piped) {
            Ok(launched) => launched,
            Err(error) => {
                let reason = node_fs::reason(&error);
                let mut code = reason.split(':').next().unwrap_or("UNKNOWN");
                // Windows: a program on no search path is refused by the standard library, with
                // no error of the system's to read; libuv says `ENOENT`.
                if cfg!(windows) && error.kind() == io::ErrorKind::NotFound {
                    code = "ENOENT";
                }
                return Ok(SyncResult {
                    error: Some(sync_failure(&file, code)),
                    ..SyncResult::default()
                });
            }
        };
        let started = Instant::now();
        let deadline = Duration::from_millis(sb_js::number::round(options.timeout) as u64);
        let mut failure = None;
        let status = loop {
            let status = child.try_wait().ok().flatten();
            captures.iter_mut().for_each(Capture::hear);
            if captures.iter().any(Capture::is_over) {
                failure = Some(sync_failure(&file, "ENOBUFS"));
            } else if let Some(status) = status
                && captures.iter().all(|capture| capture.ended)
            {
                // The child has exited and nothing holds its pipes open.
                break status.code();
            } else if options.timeout > 0.0 && started.elapsed() >= deadline {
                failure = Some(sync_failure(&file, "ETIMEDOUT"));
            }
            if failure.is_some() {
                if status.is_none() {
                    SystemHost::default().kill(f64::from(child.id()), "SIGTERM");
                }
                captures.iter_mut().for_each(Capture::close);
                break child.wait().ok().and_then(|s| s.code());
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        let stdout = captures.first();
        Ok(SyncResult {
            status,
            stdout: stdout.map(|out| String::from_utf8_lossy(&out.bytes).into_owned()),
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
    Exit(Option<i64>),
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
        let (file, args, verbatim) = invocation(command, args, options.shell);
        let start = if verbatim { spawn_verbatim } else { spawn };
        start(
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

#[cfg(test)]
mod windows_shell_tests {
    use super::windows_shell;

    #[test]
    fn takes_the_shell_as_node_does() {
        let shelled = |comspec| windows_shell(comspec, "a b".to_owned());
        for (comspec, file) in [
            (None, "cmd.exe"),
            (Some(""), "cmd.exe"),
            (Some("CMD"), "CMD"),
            (
                Some(r"C:\Windows\System32\Cmd.EXE"),
                r"C:\Windows\System32\Cmd.EXE",
            ),
        ] {
            let args = ["/d", "/s", "/c", "\"a b\""].map(str::to_owned).to_vec();
            assert_eq!(shelled(comspec), (file.to_owned(), args, true));
        }
        for other in [
            r"C:\msys\bash.exe",
            r"C:\tools\tcmd.exe",
            "C:/Windows/cmd.exe",
        ] {
            let args = ["-c", "a b"].map(str::to_owned).to_vec();
            assert_eq!(shelled(Some(other)), (other.to_owned(), args, false));
        }
    }
}
