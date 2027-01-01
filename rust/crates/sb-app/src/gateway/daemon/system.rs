//! The machine's `fork`: `node <entry> <args>` with the inherited streams and an IPC channel on
//! descriptor 3, as `child_process.fork` starts it.

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::Command;
use std::rc::Rc;

use sb_log::node_fs;
use sb_log::runtime_paths::Env;
use sb_rt::{Thrown, detach, set_immediate};
use tokio::signal::unix::{SignalKind, signal};

use super::{DaemonChild, DaemonListener, DaemonProcess, SHUTDOWN_IPC_MESSAGE};

/// This process: the `node` it forks with, and where its exit code goes.
pub struct SystemProcess {
    env: Env,
    node: String,
    /// `process.execArgv`, which `fork` hands on.
    node_args: Vec<String>,
    exit_code: Rc<Cell<i32>>,
}

impl SystemProcess {
    pub fn new(env: Env, node: String, node_args: Vec<String>) -> Self {
        Self {
            env,
            node,
            node_args,
            exit_code: Rc::default(),
        }
    }

    /// `process.exitCode`, which the program ends with.
    pub fn exit_code(&self) -> i32 {
        self.exit_code.get()
    }
}

struct SystemChild {
    pid: Option<i32>,
    /// Our end of the channel; closed once the child is gone.
    channel: RefCell<Option<UnixStream>>,
    reaped: Cell<bool>,
    listener: DaemonListener,
}

/// The name of a signal a child can end with; `None` for a number Node has no name for.
fn signal_name(number: i32) -> Option<String> {
    const NAMES: &[(i32, &str)] = &[
        (libc::SIGHUP, "SIGHUP"),
        (libc::SIGINT, "SIGINT"),
        (libc::SIGQUIT, "SIGQUIT"),
        (libc::SIGILL, "SIGILL"),
        (libc::SIGTRAP, "SIGTRAP"),
        (libc::SIGABRT, "SIGABRT"),
        (libc::SIGBUS, "SIGBUS"),
        (libc::SIGFPE, "SIGFPE"),
        (libc::SIGKILL, "SIGKILL"),
        (libc::SIGUSR1, "SIGUSR1"),
        (libc::SIGSEGV, "SIGSEGV"),
        (libc::SIGUSR2, "SIGUSR2"),
        (libc::SIGPIPE, "SIGPIPE"),
        (libc::SIGALRM, "SIGALRM"),
        (libc::SIGTERM, "SIGTERM"),
        (libc::SIGXCPU, "SIGXCPU"),
        (libc::SIGXFSZ, "SIGXFSZ"),
        (libc::SIGVTALRM, "SIGVTALRM"),
        (libc::SIGPROF, "SIGPROF"),
        (libc::SIGSYS, "SIGSYS"),
        (libc::SIGIO, "SIGIO"),
        #[cfg(target_os = "linux")]
        (libc::SIGSTKFLT, "SIGSTKFLT"),
        #[cfg(target_os = "linux")]
        (libc::SIGPWR, "SIGPWR"),
    ];
    NAMES
        .iter()
        .find(|(n, _)| *n == number)
        .map(|(_, name)| (*name).to_owned())
}

impl DaemonChild for SystemChild {
    fn pid(&self) -> Option<i32> {
        self.pid
    }

    fn kill(&self, signal: &str) {
        let number = match signal {
            "SIGKILL" => libc::SIGKILL,
            _ => libc::SIGTERM,
        };
        if let Some(pid) = self.pid
            && !self.reaped.get()
        {
            // SAFETY: the pid is our unreaped child's.
            #[allow(unsafe_code)]
            unsafe {
                libc::kill(pid, number);
            }
        }
    }

    fn connected(&self) -> bool {
        self.channel.borrow().is_some()
    }

    fn send_shutdown(&self, done: Box<dyn FnOnce(bool)>) {
        let sent = self
            .channel
            .borrow_mut()
            .as_mut()
            .is_some_and(|c| writeln!(c, "{SHUTDOWN_IPC_MESSAGE}").is_ok());
        detach("daemon-send", async move {
            set_immediate().await;
            done(!sent);
            Ok(())
        });
    }
}

/// The child, the channel's far end on descriptor 3.
fn spawn_node(
    process: &SystemProcess,
    entry_point: &str,
    args: &[String],
    env: &Env,
) -> std::io::Result<(tokio::process::Child, UnixStream)> {
    let (ours, theirs) = UnixStream::pair()?;
    let theirs = OwnedFd::from(theirs);
    let raw = theirs.as_raw_fd();
    let mut command = Command::new(&process.node);
    command
        .args(&process.node_args)
        .arg(entry_point)
        .args(args)
        .env_clear()
        .envs(env)
        .env("NODE_CHANNEL_FD", "3")
        .env("NODE_CHANNEL_SERIALIZATION_MODE", "json");
    // SAFETY: only async-signal-safe calls between the fork and the exec.
    #[allow(unsafe_code)]
    unsafe {
        command.pre_exec(move || {
            let moved = if raw == 3 {
                libc::fcntl(3, libc::F_SETFD, 0)
            } else {
                libc::dup2(raw, 3)
            };
            if moved < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = tokio::process::Command::from(command).spawn()?;
    drop(theirs);
    Ok((child, ours))
}

impl DaemonProcess for SystemProcess {
    fn env(&self) -> Env {
        self.env.clone()
    }

    fn platform(&self) -> String {
        match std::env::consts::OS {
            "macos" => "darwin",
            other => other,
        }
        .to_owned()
    }

    fn fork(
        &self,
        entry_point: &str,
        args: &[String],
        env: Env,
        listener: DaemonListener,
    ) -> Rc<dyn DaemonChild> {
        match spawn_node(self, entry_point, args, &env) {
            Ok((mut child, channel)) => {
                let handle = Rc::new(SystemChild {
                    pid: child.id().and_then(|p| i32::try_from(p).ok()),
                    channel: RefCell::new(Some(channel)),
                    reaped: Cell::new(false),
                    listener,
                });
                let heard = handle.clone();
                detach("daemon-child", async move {
                    let status = child.wait().await.map_err(|e| Thrown(e.to_string()))?;
                    heard.reaped.set(true);
                    heard.channel.take();
                    let signal = status.signal().and_then(signal_name);
                    // A signal without a name reads as an exit with code 0.
                    let code = status.code().map(i64::from).or(if signal.is_none() {
                        Some(0)
                    } else {
                        None
                    });
                    (heard.listener)(super::DaemonChildEvent::Exit { code, signal });
                    Ok(())
                });
                handle
            }
            Err(error) => {
                // A child that could not start says so later, and never exits.
                let reason = node_fs::reason(&error);
                let code = reason.split(':').next().unwrap_or_default();
                let message = format!("spawn {} {code}", self.node);
                let handle = Rc::new(SystemChild {
                    pid: None,
                    channel: RefCell::new(None),
                    reaped: Cell::new(true),
                    listener,
                });
                let heard = handle.clone();
                detach("daemon-child", async move {
                    set_immediate().await;
                    (heard.listener)(super::DaemonChildEvent::Error(message));
                    Ok(())
                });
                handle
            }
        }
    }

    fn on_signal(&self, name: &'static str, handler: Rc<dyn Fn()>) {
        let kind = match name {
            "SIGINT" => SignalKind::interrupt(),
            _ => SignalKind::terminate(),
        };
        let Ok(mut stream) = signal(kind) else { return };
        detach("daemon-signal", async move {
            while stream.recv().await.is_some() {
                handler();
            }
            Ok(())
        });
    }

    fn set_exit_code(&self, code: i32) {
        self.exit_code.set(code);
    }

    fn exit(&self, code: i32) {
        std::process::exit(code);
    }
}
