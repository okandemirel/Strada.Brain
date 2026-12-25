//! What the script reads of its process, and where it writes.

use std::io::{self, IsTerminal, Read, Write};
use std::process::Command;
use std::rc::Rc;

use sb_log::runtime_paths::{self, Env, Platform};

/// The process's terminal.
pub trait Console {
    /// `console.log`.
    fn log(&self, line: &str);
    /// `console.error`.
    fn error(&self, line: &str);
    /// `process.stdout.write`.
    fn write(&self, text: &str);
    /// `isatty(0)`.
    fn is_tty(&self) -> bool;
    /// `readSync(0, buffer)`.
    fn read(&self, buffer: &mut [u8]) -> io::Result<usize>;
}

/// The real streams. As `console.log`, a write that fails is dropped.
pub struct StdConsole;

impl Console for StdConsole {
    fn log(&self, line: &str) {
        let _ = writeln!(io::stdout(), "{line}");
    }

    fn error(&self, line: &str) {
        let _ = writeln!(io::stderr(), "{line}");
    }

    fn write(&self, text: &str) {
        let mut out = io::stdout();
        let _ = out.write_all(text.as_bytes());
        let _ = out.flush();
    }

    fn is_tty(&self) -> bool {
        io::stdin().is_terminal()
    }

    fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        // `Stdin` keeps a buffer of its own and would take more than was asked for.
        #[cfg(unix)]
        {
            use std::os::fd::AsFd;
            let mut file = std::fs::File::from(io::stdin().as_fd().try_clone_to_owned()?);
            file.read(buffer)
        }
        #[cfg(not(unix))]
        {
            io::stdin().read(buffer)
        }
    }
}

/// How the script stops early.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LauncherError {
    /// `process.exit(code)`.
    #[error("process.exit({0})")]
    Exit(i32),
    /// An error nobody catches; the text is Node's `message`.
    #[error("{0}")]
    Uncaught(String),
}

/// The script's process: what `ROOT_DIR`, `process` and `os` say.
#[derive(Clone)]
pub struct Launcher {
    /// `ROOT_DIR`: the folder above `scripts/`.
    pub root_dir: String,
    /// `process.execPath`: the Node the app is run with.
    pub exec_path: String,
    /// `process.platform`.
    pub platform: Platform,
    /// `process.env`.
    pub env: Env,
    /// Children get the process's own environment, byte for byte, and not `env`.
    pub inherit_env: bool,
    /// `os.homedir()`.
    pub home_dir: String,
    pub console: Rc<dyn Console>,
}

/// The names the script reads. Windows finds them whatever their case.
const READ_NAMES: [&str; 14] = [
    "STRADA_LAUNCH_CWD",
    "STRADA_HOME",
    "STRADA_SOURCE_CHECKOUT",
    "STRADA_SKIP_STALE_REBUILD",
    "STRADA_NODE_PATH",
    "STRADA_LAUNCHER_PATH",
    "XDG_BIN_HOME",
    "XDG_CONFIG_HOME",
    "ZDOTDIR",
    "SHELL",
    "LOCALAPPDATA",
    "USERPROFILE",
    "PATH",
    "Path",
];

/// `process.env` as a map, in which the names the script reads are found as Windows finds them.
pub(crate) fn process_env() -> Env {
    let mut env = runtime_paths::process_env();
    if cfg!(windows) {
        for name in READ_NAMES {
            let found = env
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone());
            if let Some(value) = found {
                env.insert(name.to_owned(), value);
            }
        }
    }
    env
}

/// `os.homedir()`.
fn home_dir() -> String {
    if cfg!(windows) {
        std::env::home_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        runtime_paths::home_dir()
    }
}

impl Launcher {
    pub fn from_process(root_dir: String, exec_path: String) -> Self {
        Launcher {
            root_dir,
            exec_path,
            platform: Platform::current(),
            env: process_env(),
            inherit_env: true,
            home_dir: home_dir(),
            console: Rc::new(StdConsole),
        }
    }

    /// `env[name]`.
    pub(crate) fn var(&self, name: &str) -> Option<&str> {
        self.env.get(name).map(String::as_str)
    }

    /// A child's `process.env`.
    pub(crate) fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        if !self.inherit_env {
            command.env_clear().envs(&self.env);
        }
        command
    }

    /// A call's `env` option: the given one, else `process.env`.
    pub(crate) fn env_or_own<'a>(&'a self, given: Option<&'a Env>) -> &'a Env {
        given.unwrap_or(&self.env)
    }
}

/// `value || undefined` of a string option.
pub(crate) fn said(value: Option<&str>) -> Option<&str> {
    value.filter(|v| !v.is_empty())
}
