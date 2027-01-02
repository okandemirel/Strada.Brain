//! The shadow run: one input fed to the original and to the port, one after the other in the
//! same place, and everything each did compared: how it left, what it wrote, every file, the
//! rows of every database and every request to the provider sink. `crash` stops a run at a
//! named point and compares what each side recovers.
//!
//! The place is the same path for both, so that no path has to be rewritten: `<root>/project`
//! is the working directory and `<root>/home` the home. Only the process id is normalised.
//! The environment is cleared. What a program leaves running is reported and ended. The
//! original's Node processes cannot reach any network but the sink (`node/shadow.mjs`); a
//! program of another kind that it starts is not fenced, and neither is the port, which only
//! has nothing to reach with.

mod crash;
mod database;
mod effects;
mod group;
// Talks to a daemon by signals.
#[cfg(unix)]
mod live;
mod ws;

use std::ffi::OsString;
use std::fmt;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sb_js::json::Value;
use sb_log::node_fs::{set_mode, symlink};

pub use crash::{Crash, Matrix};
pub use effects::{Effects, Entry, Exit, differences};
#[cfg(unix)]
pub use live::{PATIENCE, Running};
pub use ws::{Frame, WebSocket};

use group::Group;

use crate::TempDir;
use crate::sink::{Responder, Sink};
use crate::temp::remove_tree;

/// How one of the two is started.
#[derive(Clone, Debug)]
pub struct Side {
    pub program: OsString,
    /// Before the arguments of the input.
    pub args: Vec<OsString>,
    /// Over the environment of the run and of the input.
    pub env: Vec<(OsString, OsString)>,
}

impl Side {
    pub fn new(program: impl Into<OsString>) -> Side {
        Side {
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Side {
        self.args.push(arg.into());
        self
    }

    pub fn env(mut self, name: impl Into<OsString>, value: impl Into<OsString>) -> Side {
        self.env.push((name.into(), value.into()));
        self
    }

    /// The original: `script`, a path in this repository, under `node` with the TypeScript
    /// loader, the sink-only network and the crash points.
    pub fn original(script: &str) -> Side {
        // `rust/crates/sb-replay` is three folders down.
        let repository = concat!(env!("CARGO_MANIFEST_DIR"), "/../../..");
        let here = env!("CARGO_MANIFEST_DIR");
        // The loader's own deprecation warning is not the program's output.
        Side::new("node")
            .arg("--no-deprecation")
            .arg("--import")
            .arg(module(format!(
                "{repository}/node_modules/tsx/dist/loader.mjs"
            )))
            .arg("--import")
            .arg(module(format!("{here}/node/shadow.mjs")))
            .arg("--import")
            .arg(module(format!("{here}/node/crash.mjs")))
            .arg(format!("{repository}/{script}"))
            .env("TSX_TSCONFIG_PATH", format!("{repository}/tsconfig.json"))
    }
}

/// What `node --import` takes for a file: its path, and on Windows its URL, since a drive letter
/// reads as a scheme there.
fn module(path: String) -> String {
    if cfg!(windows) {
        format!("file:///{}", path.replace('\\', "/"))
    } else {
        path
    }
}

/// What a file of the input is.
#[derive(Clone, Debug)]
pub enum Seed {
    File { bytes: Vec<u8>, mode: u32 },
    Dir,
    Link(String),
}

impl Seed {
    pub fn text(content: &str) -> Seed {
        Seed::File {
            bytes: content.as_bytes().to_vec(),
            mode: 0o644,
        }
    }
}

/// The one input both sides are given.
#[derive(Clone, Debug, Default)]
pub struct Input {
    pub args: Vec<String>,
    pub stdin: Vec<u8>,
    pub env: Vec<(String, String)>,
    /// Paths under the root: `home/...` and `project/...`. A run that resumes, and so the
    /// recovery of a crash, writes none of them.
    pub files: Vec<(String, Seed)>,
}

#[derive(Debug)]
pub enum ShadowError {
    Io(io::Error),
    /// The process did not end in time.
    Hung {
        stderr: String,
    },
    /// The process ended without reaching the crash point.
    NotReached {
        point: String,
        stderr: String,
    },
}

impl fmt::Display for ShadowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShadowError::Io(e) => write!(f, "shadow run: {e}"),
            ShadowError::Hung { stderr } => write!(f, "the process did not end; stderr: {stderr}"),
            ShadowError::NotReached { point, stderr } => {
                write!(f, "never reached \"{point}\"; stderr: {stderr}")
            }
        }
    }
}

impl std::error::Error for ShadowError {}

impl From<io::Error> for ShadowError {
    fn from(e: io::Error) -> Self {
        ShadowError::Io(e)
    }
}

/// Reads a database file (a copy of it) as `schema::dump` gives it.
pub type DumpDatabase = Box<dyn Fn(&str) -> Result<Value, String>>;

/// The place both sides run in, one after the other.
pub struct Bench {
    scratch: TempDir,
    /// The modification time of every seeded file, where the runs are laid beside a recording.
    seeded_at: Option<std::time::SystemTime>,
    databases: Option<DumpDatabase>,
    sink: Option<(Sink, Box<dyn Fn() -> Responder>)>,
    pub timeout: Duration,
    /// How long a step of a daemon's script waits for the state it needs: [`PATIENCE`], and
    /// more for a comparison that has to hold on a machine many times loaded.
    pub patience: Duration,
}

/// What the process itself did.
struct Ran {
    pid: u32,
    exit: Exit,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    stopped_at: Option<String>,
    left_running: bool,
}

fn drain(mut from: impl Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
    let (send, received) = mpsc::channel();
    std::thread::spawn(move || {
        let mut all = Vec::new();
        // What was read before an error still counts.
        let _ = from.read_to_end(&mut all);
        let _ = send.send(all);
    });
    received
}

impl Bench {
    pub fn new() -> io::Result<Bench> {
        Ok(Bench {
            scratch: TempDir::new()?,
            seeded_at: None,
            databases: None,
            sink: None,
            timeout: Duration::from_secs(300),
            patience: PATIENCE,
        })
    }

    /// As [`Bench::new`], with its scratch folder at `folder`, for runs that are laid beside a
    /// recording: every run has the same paths. One such bench at a time.
    pub fn at(folder: &str) -> io::Result<Bench> {
        Ok(Bench {
            scratch: TempDir::fixed(folder)?,
            // 2026-01-01T00:00:00Z.
            seeded_at: Some(std::time::UNIX_EPOCH + Duration::from_secs(1_767_225_600)),
            databases: None,
            sink: None,
            timeout: Duration::from_secs(300),
            patience: PATIENCE,
        })
    }

    /// Database files are compared by their definitions and rows, read with `dump`; without it
    /// they are compared byte for byte.
    pub fn with_databases(mut self, dump: DumpDatabase) -> Bench {
        self.databases = Some(dump);
        self
    }

    /// A provider sink for both sides, at one address (`SB_SINK_ORIGIN`), answering each run
    /// from a fresh `responder`.
    pub fn with_sink(mut self, responder: impl Fn() -> Responder + 'static) -> io::Result<Bench> {
        self.sink = Some((Sink::start(responder())?, Box::new(responder)));
        Ok(self)
    }

    /// `SB_SINK_ORIGIN` as the sides get it.
    pub fn sink_origin(&self) -> Option<String> {
        self.sink.as_ref().map(|(sink, _)| sink.origin())
    }

    /// The folder both sides are given: `home` and `project` are under it.
    pub fn root(&self) -> String {
        self.scratch.join("root")
    }

    /// Both ran in turn from the same files.
    pub fn run(&self, side: &Side, input: &Input) -> Result<Effects, ShadowError> {
        self.seed(input)?;
        self.resume(side, input)
    }

    /// Runs in what is there.
    pub fn resume(&self, side: &Side, input: &Input) -> Result<Effects, ShadowError> {
        self.rewind_sink();
        let ran = self.process(side, input, None)?;
        self.effects(ran)
    }

    fn rewind_sink(&self) {
        if let Some((sink, responder)) = &self.sink {
            sink.reset(responder());
        }
    }

    fn seed(&self, input: &Input) -> io::Result<()> {
        let root = self.root();
        for folder in [&root, &self.scratch.join("tmp")] {
            if Path::new(folder).exists() {
                remove_tree(Path::new(folder))?;
            }
        }
        std::fs::create_dir_all(format!("{root}/home"))?;
        std::fs::create_dir_all(format!("{root}/project"))?;
        // Where a test keeps an install of its own (`STRADA_INSTALL_ROOT`), it names its files.
        std::fs::create_dir_all(self.scratch.join("tmp"))?;
        for (name, seed) in &input.files {
            let full = format!("{root}/{name}");
            if let Some(parent) = Path::new(&full).parent() {
                std::fs::create_dir_all(parent)?;
            }
            match seed {
                Seed::Dir => std::fs::create_dir_all(&full)?,
                Seed::Link(target) => symlink(target, &full)?,
                Seed::File { bytes, mode } => {
                    std::fs::write(&full, bytes)?;
                    if let Some(at) = self.seeded_at {
                        std::fs::File::options()
                            .write(true)
                            .open(&full)?
                            .set_modified(at)?;
                    }
                    set_mode(&full, *mode)?;
                }
            }
        }
        Ok(())
    }

    /// The process of `side` as it is started: its environment, folder and pipes.
    fn command(&self, side: &Side, input: &Input, stop: Option<&Crash>, announce: &str) -> Command {
        let root = self.root();
        let mut command = Command::new(&side.program);
        command
            .args(&side.args)
            .args(&input.args)
            .current_dir(format!("{root}/project"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", format!("{root}/home"))
            .env("USERPROFILE", format!("{root}/home"))
            .env("STRADA_HOME", format!("{root}/home/.strada"))
            .env("TMPDIR", self.scratch.join("tmp"))
            .env("TZ", "UTC")
            .env("LANG", "en_US.UTF-8");
        // Without these Windows cannot start Node, or a command through it.
        #[cfg(windows)]
        {
            for name in ["SystemRoot", "windir", "ComSpec", "PATHEXT"] {
                if let Some(value) = std::env::var_os(name) {
                    command.env(name, value);
                }
            }
            let tmp = self.scratch.join("tmp");
            command.env("TEMP", &tmp).env("TMP", &tmp);
        }
        if let Some((sink, _)) = &self.sink {
            command.env("SB_SINK_ORIGIN", sink.origin());
        }
        if let Some(crash) = stop {
            command
                .env("SB_CRASH_AT", &crash.at)
                .env("SB_CRASH_NTH", crash.nth.to_string())
                .env("SB_CRASH_ANNOUNCE", announce);
        }
        command
            .envs(input.env.iter().map(|(k, v)| (k, v)))
            .envs(side.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // A group of its own, so that what it starts can be ended with it.
        Group::prepare(&mut command);
        command
    }

    /// Runs the process to its end, or, when `stop` names a file, until that file is there, at
    /// which it is killed. A process that ends without it was not stopped.
    fn process(
        &self,
        side: &Side,
        input: &Input,
        stop: Option<&Crash>,
    ) -> Result<Ran, ShadowError> {
        let announce = self.scratch.join("announce");
        let _ = std::fs::remove_file(&announce);
        let mut child = self.command(side, input, stop, &announce).spawn()?;
        let group = Group::of(&child)?;
        let pid = child.id();
        if let Some(mut pipe) = child.stdin.take() {
            let bytes = input.stdin.clone();
            // A program that leaves without reading is not a failed run.
            std::thread::spawn(move || pipe.write_all(&bytes));
        }
        let stdout = child.stdout.take().map(drain);
        let stderr = child.stderr.take().map(drain);
        let started = Instant::now();
        let mut reached = false;
        let mut hung = false;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            reached = stop.is_some() && Path::new(&announce).exists();
            hung = started.elapsed() > self.timeout;
            if reached || hung {
                group.kill()?;
                child.kill()?;
                break child.wait()?;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        // Before the pipes are read: what is left running may hold them.
        let left_running = !reached && !hung && group.end()?;
        // One that left the group (`setsid`) is out of reach, and may hold them still.
        let collect = |pipe: Option<mpsc::Receiver<Vec<u8>>>| match pipe {
            Some(pipe) => pipe
                .recv_timeout(Duration::from_secs(10))
                .map_err(|_| io::Error::other("a pipe of the process stayed open")),
            None => Ok(Vec::new()),
        };
        let (stdout, stderr) = (collect(stdout)?, collect(stderr)?);
        let said = || String::from_utf8_lossy(&stderr).into_owned();
        if hung {
            return Err(ShadowError::Hung { stderr: said() });
        }
        if let Some(crash) = stop
            && !reached
        {
            return Err(ShadowError::NotReached {
                point: format!("{} #{}", crash.at, crash.nth),
                stderr: said(),
            });
        }
        let stopped_at = match stop {
            Some(_) => Some(std::fs::read_to_string(&announce)?),
            None => None,
        };
        Ok(Ran {
            left_running,
            stopped_at,
            pid,
            exit: group::exit(status, reached),
            stdout,
            stderr,
        })
    }
}
