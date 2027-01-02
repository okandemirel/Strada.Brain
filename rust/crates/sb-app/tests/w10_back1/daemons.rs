//! Daemons and commands as a shell starts them: the port is the `strada` program itself, whose
//! command line the other engine reads. One invented home and install.

use std::io::Read;
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sb_replay::TempDir;
use sb_replay::shadow::{Frame, PATIENCE, Seed, WebSocket};
use sb_replay::sink::Sink;

use super::common::Engine;
use super::world;

/// A place with an install the daemons and commands share.
pub struct Place {
    _scratch: TempDir,
    pub sink: Sink,
    pub root: String,
    env: Vec<(String, String)>,
}

impl Place {
    pub fn new() -> Place {
        let scratch = TempDir::new().unwrap();
        let root = std::fs::canonicalize(scratch.path())
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let answers = world::answers(|_| Some("Recorded reply.".to_owned()));
        let sink = Sink::start(answers()).unwrap();
        let bench = super::common::bench()
            .with_sink(world::answers(|_| Some("unused".to_owned())))
            .unwrap();
        let input = world::input(&bench, 1, &[]);
        let mut env: Vec<(String, String)> = input
            .env
            .into_iter()
            .map(|(k, v)| (k, v.replace(&bench.root(), &root)))
            .map(|(k, v)| {
                let sunk = k == "OLLAMA_BASE_URL";
                (k, if sunk { sink.origin() } else { v })
            })
            .collect();
        env.retain(|(k, _)| k != "STRADA_INSTALL_ROOT");
        // The daemons here are only started and stopped: nothing is indexed.
        env.push(("STRADA_VAULT_ENABLED".to_owned(), "false".to_owned()));
        // A start asks whether the dashboard's port is free, with the dashboard off too: a port of
        // its own, and not the one every other daemon on the machine asks for.
        env.retain(|(k, _)| k != "DASHBOARD_PORT");
        env.push(("DASHBOARD_PORT".to_owned(), world::free_port().to_string()));
        env.push(("STRADA_INSTALL_ROOT".to_owned(), format!("{root}/install")));
        std::fs::create_dir_all(format!("{root}/install")).unwrap();
        // An install with sources of its own: the original takes the folder its `src` lies in
        // for the install, and counts a process by it. The port's program lies in `bin`.
        for name in ["src", "scripts", "package.json", "tsconfig.json"] {
            let copied = Command::new("/bin/cp")
                .args(["-R", &format!("{}/{name}", world::repository())])
                .arg(format!("{root}/install/{name}"))
                .status();
            assert!(copied.is_ok_and(|s| s.success()), "cp {name}");
        }
        for (name, seed) in input
            .files
            .iter()
            .filter(|(name, _)| name != "install/src" && name != "install/package.json")
        {
            let full = format!("{root}/{name}");
            std::fs::create_dir_all(Path::new(&full).parent().unwrap()).unwrap();
            match seed {
                Seed::Dir => std::fs::create_dir_all(&full).unwrap(),
                Seed::Link(target) => std::os::unix::fs::symlink(target, &full).unwrap(),
                Seed::File { bytes, mode } => {
                    std::fs::write(&full, bytes).unwrap();
                    sb_log::node_fs::set_mode(&full, *mode).unwrap();
                }
            }
        }
        std::fs::create_dir_all(format!("{root}/home/tmp")).unwrap();
        std::fs::create_dir_all(format!("{root}/install")).unwrap();
        std::fs::create_dir_all(format!("{root}/install/bin")).unwrap();
        let built = env!("CARGO_BIN_EXE_strada");
        let placed = format!("{root}/install/bin/strada");
        if std::fs::hard_link(built, &placed).is_err() {
            std::fs::copy(built, &placed).unwrap();
        }
        Place {
            _scratch: scratch,
            sink,
            root,
            env,
        }
    }

    /// A variable every daemon and command of this place is given.
    pub fn set(&mut self, name: &str, value: &str) {
        self.env.retain(|(k, _)| k != name);
        self.env.push((name.to_owned(), value.to_owned()));
    }

    /// A source checkout stays in the folder it was started from, which is what the process
    /// list is matched by.
    pub fn as_a_checkout(&mut self) {
        for (name, value) in &mut self.env {
            if name == "STRADA_SOURCE_CHECKOUT" {
                *value = "true".to_owned();
            }
        }
    }

    /// `node src/index.ts` or the installed program, with `args`, in `folder` under the place.
    pub fn command(&self, engine: Engine, folder: &str, web: u16, args: &[&str]) -> Command {
        let root = &self.root;
        let mut command = match engine {
            Engine::Node => {
                let side = world::original();
                let mut command = Command::new(&side.program);
                for arg in &side.args {
                    // The install's own copy of the sources.
                    if arg.to_string_lossy().ends_with("/src/index.ts") {
                        command.arg(format!("{root}/install/src/index.ts"));
                    } else {
                        command.arg(arg);
                    }
                }
                for (name, value) in &side.env {
                    command.env(name, value);
                }
                command
            }
            Engine::Rust => Command::new(format!("{}/install/bin/strada", self.root)),
        };
        // `env` replaces what was set above, so the side's own variables are set again.
        let side = world::original();
        command.env_clear();
        if engine == Engine::Node {
            for (name, value) in &side.env {
                command.env(name, value);
            }
        } else {
            command.env("STRADA_ENGINE", "rust");
        }
        for (name, value) in &self.env {
            command.env(name, value);
        }
        let fence = format!("{web},{}", self.sink_port());
        command
            .env("HOME", format!("{root}/home"))
            .env("USERPROFILE", format!("{root}/home"))
            .env("STRADA_HOME", format!("{root}/home/.strada"))
            .env("TMPDIR", format!("{root}/home/tmp"))
            .env("TZ", "UTC")
            .env("LANG", "en_US.UTF-8")
            .env("SB_SINK_ORIGIN", self.sink.origin())
            .env("SB_FENCE_LOCAL", fence)
            .env("WEB_CHANNEL_PORT", web.to_string())
            .args(args)
            .current_dir(format!("{root}/{folder}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn sink_port(&self) -> String {
        let origin = self.sink.origin();
        origin.rsplit(':').next().unwrap_or_default().to_owned()
    }

    /// The runtime lock files there are.
    pub fn locks(&self) -> Vec<String> {
        let root = &self.root;
        let mut found = Vec::new();
        for folder in [
            format!("{root}/home/.strada/locks"),
            format!("{root}/home/.strada/.strada/locks"),
            format!("{root}/install/.strada"),
        ] {
            let Ok(entries) = std::fs::read_dir(folder) else {
                continue;
            };
            found.extend(
                entries
                    .filter_map(Result::ok)
                    .map(|e| e.path().to_string_lossy().into_owned())
                    .filter(|p| p.ends_with("runtime.lock")),
            );
        }
        found
    }
}

/// A process with what it said, ended when dropped.
pub struct Process {
    pid: u32,
    child: Arc<Mutex<Child>>,
    said: Arc<Mutex<(String, String)>>,
    readers: Vec<std::thread::JoinHandle<()>>,
}

fn read(
    mut from: impl Read + Send + 'static,
    to: Arc<Mutex<(String, String)>>,
    out: bool,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut piece = [0u8; 4096];
        while let Ok(n) = from.read(&mut piece) {
            if n == 0 {
                break;
            }
            let text = String::from_utf8_lossy(&piece[..n]).into_owned();
            let mut said = to.lock().unwrap();
            if out {
                said.0.push_str(&text);
            } else {
                said.1.push_str(&text);
            }
        }
    })
}

impl Process {
    pub fn spawn(mut command: Command) -> Process {
        // A group of its own, so that what a supervisor starts ends with it.
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn().unwrap();
        let pid = child.id();
        let said = Arc::new(Mutex::new((String::new(), String::new())));
        let readers = vec![
            read(child.stdout.take().unwrap(), Arc::clone(&said), true),
            read(child.stderr.take().unwrap(), Arc::clone(&said), false),
        ];
        let child = Arc::new(Mutex::new(child));
        // Reaped as soon as it ends: a command that stops a daemon asks whether its pid is
        // still there, and a process nobody waited for still is.
        let reaped = Arc::clone(&child);
        std::thread::spawn(move || {
            while matches!(reaped.lock().unwrap().try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        Process {
            pid,
            child,
            said,
            readers,
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn stdout(&self) -> String {
        self.said.lock().unwrap().0.clone()
    }

    pub fn stderr(&self) -> String {
        self.said.lock().unwrap().1.clone()
    }

    pub fn ended(&mut self) -> Option<Option<i32>> {
        let mut child = self.child.lock().unwrap();
        child.try_wait().unwrap().map(|s| s.code())
    }

    /// Waits for the end, at most `PATIENCE`.
    pub fn end(&mut self) -> Option<i32> {
        let started = Instant::now();
        loop {
            if let Some(code) = self.ended() {
                let waiting = Instant::now();
                while self.readers.iter().any(|r| !r.is_finished())
                    && waiting.elapsed() < Duration::from_secs(10)
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                return code;
            }
            if started.elapsed() >= PATIENCE {
                panic!(
                    "the process did not end\nstdout: {}\nstderr: {}",
                    self.stdout(),
                    self.stderr()
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Waits until the web port answers. A process that ended is a failure.
    pub fn serving(&mut self, web: u16) {
        let started = Instant::now();
        while TcpStream::connect(("127.0.0.1", web)).is_err() {
            if self.ended().is_some() || started.elapsed() >= PATIENCE {
                panic!(
                    "nothing serves on {web}\nstdout: {}\nstderr: {}",
                    self.stdout(),
                    self.stderr()
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Waits until the daemon is up and at rest. "running" is said a moment before the handlers
    /// for a stop are in place, so a daemon that is to be stopped has to have gone quiet.
    pub fn up(&mut self, web: u16) {
        self.serving(web);
        let started = Instant::now();
        while !self.stdout().contains("Strada Brain is running!") {
            if self.ended().is_some() || started.elapsed() >= PATIENCE {
                panic!(
                    "not running\nstdout: {}\nstderr: {}",
                    self.stdout(),
                    self.stderr()
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.quiet(Duration::from_secs(2));
    }

    /// Waits until its output stops growing.
    pub fn quiet(&mut self, quiet: Duration) {
        let started = Instant::now();
        let (mut seen, mut since) = (0, Instant::now());
        while since.elapsed() < quiet {
            let now = self.stdout().len() + self.stderr().len();
            if now != seen {
                seen = now;
                since = Instant::now();
            }
            if started.elapsed() >= PATIENCE {
                panic!("never at rest: {}", self.stdout());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn signal(&self, signal: &str) {
        let _ = Command::new("/bin/kill")
            .args([signal, &self.pid().to_string()])
            .status();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let group = format!("-{}", self.pid);
        let _ = Command::new("/bin/kill")
            .args(["-KILL", "--", &group])
            .stderr(Stdio::null())
            .status();
        let mut child = self
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// A command to its end: exit code and what it said.
pub fn ran(command: Command) -> (Option<i32>, String, String) {
    let mut process = Process::spawn(command);
    let code = process.end();
    (code, process.stdout(), process.stderr())
}

/// A web client whose waits watch a [`Process`].
impl super::script::Web {
    pub fn connect(port: u16) -> WebOf {
        let started = Instant::now();
        let mut socket = loop {
            match WebSocket::connect(port, "/ws") {
                Ok(socket) => break socket,
                Err(e) if started.elapsed() >= PATIENCE => panic!("the web port: {e}"),
                Err(_) => {}
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        socket.send_text(r#"{"type":"session_init"}"#).unwrap();
        WebOf { socket }
    }
}

pub struct WebOf {
    socket: WebSocket,
}

impl WebOf {
    /// Says `text` and waits for the sink's reply to come back.
    pub fn say_and_wait(&mut self, text: &str, daemon: &mut Process) {
        self.say_until(text, "Recorded reply.", daemon);
    }

    /// Says `text` and waits for a frame that holds `wanted`.
    pub fn say_until(&mut self, text: &str, wanted: &str, daemon: &mut Process) {
        let frame = format!(
            r#"{{"type":"message","text":{},"clientMessageId":"m"}}"#,
            world::quoted(text)
        );
        self.socket.send_text(&frame).unwrap();
        let started = Instant::now();
        loop {
            if let Some(Frame::Text(said)) = self.socket.next(Duration::from_millis(50)).unwrap()
                && said.contains(wanted)
            {
                return;
            }
            if daemon.ended().is_some() || started.elapsed() >= PATIENCE {
                panic!("no answer: {}", daemon.stdout());
            }
        }
    }
}
