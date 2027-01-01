//! The runtime's own `process`: its signals, the supervisor's IPC channel, and what escapes the
//! kernel's tasks.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_js::json::parse;
use sb_log::runtime_paths::Env;
use sb_rt::{Hooks, detach};

use super::{Failure, ProcEvent, ProcListener, ShutdownProcess};

/// `process` of the runtime. Make it before the kernel runs, give the kernel [`hooks`], and
/// register the handlers on it inside the run.
///
/// [`hooks`]: SystemProcess::hooks
pub struct SystemProcess {
    listeners: Rc<RefCell<HashMap<&'static str, Vec<ProcListener>>>>,
    env: Env,
}

fn dispatch(
    listeners: &RefCell<HashMap<&'static str, Vec<ProcListener>>>,
    event: &str,
    payload: &ProcEvent,
) -> bool {
    let heard = listeners.borrow().get(event).cloned().unwrap_or_default();
    for listener in &heard {
        listener(payload.clone());
    }
    !heard.is_empty()
}

impl SystemProcess {
    pub fn new(env: Env) -> Self {
        Self {
            listeners: Rc::default(),
            env,
        }
    }

    /// `process.listenerCount(event)`.
    pub fn listener_count(&self, event: &str) -> usize {
        self.listeners.borrow().get(event).map_or(0, Vec::len)
    }

    /// `process.emit(event, event)` of a signal.
    pub fn emit(&self, event: &str) -> bool {
        dispatch(&self.listeners, event, &ProcEvent::Signal)
    }

    /// Node's `uncaughtException` and `unhandledRejection`. With no handler registered yet the
    /// failure ends the run, as it ends a Node process.
    pub fn hooks(&self) -> Hooks {
        let rejected = self.listeners.clone();
        let uncaught = self.listeners.clone();
        Hooks {
            rejection: Box::new(move |name, thrown| {
                let failure = ProcEvent::Failure(Failure::Error {
                    message: thrown.0.clone(),
                    stack: None,
                });
                if !dispatch(&rejected, "unhandledRejection", &failure) {
                    (Hooks::default().rejection)(name, thrown);
                }
            }),
            uncaught: Box::new(move |thrown| {
                let failure = ProcEvent::Failure(Failure::Error {
                    message: thrown.0.clone(),
                    stack: None,
                });
                if !dispatch(&uncaught, "uncaughtException", &failure) {
                    (Hooks::default().uncaught)(thrown);
                }
            }),
        }
    }
}

impl ShutdownProcess for SystemProcess {
    fn on(&self, event: &'static str, listener: ProcListener) {
        let first = {
            let mut listeners = self.listeners.borrow_mut();
            let entry = listeners.entry(event).or_default();
            entry.push(listener);
            entry.len() == 1
        };
        if !first {
            return;
        }
        match event {
            "SIGTERM" | "SIGINT" | "SIGHUP" => watch_signal(event, self.listeners.clone()),
            "message" => watch_channel(&self.env, self.listeners.clone()),
            _ => {}
        }
    }

    fn exit(&self, code: i32) {
        std::process::exit(code);
    }
}

type Listeners = Rc<RefCell<HashMap<&'static str, Vec<ProcListener>>>>;

#[cfg(unix)]
fn watch_signal(name: &'static str, listeners: Listeners) {
    use tokio::signal::unix::{SignalKind, signal};
    let kind = match name {
        "SIGTERM" => SignalKind::terminate(),
        "SIGINT" => SignalKind::interrupt(),
        _ => SignalKind::hangup(),
    };
    let Ok(mut stream) = signal(kind) else { return };
    detach("shutdown-signal", async move {
        while stream.recv().await.is_some() {
            dispatch(&listeners, name, &ProcEvent::Signal);
        }
        Ok(())
    });
}

/// Node on Windows hears Ctrl+C as SIGINT and the console closing as SIGHUP; a SIGTERM is never
/// delivered there.
#[cfg(windows)]
fn watch_signal(name: &'static str, listeners: Listeners) {
    match name {
        "SIGINT" => {
            // One listener throughout: with none, the system ends the process at a Ctrl+C.
            let Ok(mut interrupts) = tokio::signal::windows::ctrl_c() else {
                return;
            };
            detach("shutdown-signal", async move {
                while interrupts.recv().await.is_some() {
                    dispatch(&listeners, name, &ProcEvent::Signal);
                }
                Ok(())
            });
        }
        "SIGHUP" => {
            let Ok(mut closed) = tokio::signal::windows::ctrl_close() else {
                return;
            };
            detach("shutdown-signal", async move {
                while closed.recv().await.is_some() {
                    dispatch(&listeners, name, &ProcEvent::Signal);
                }
                Ok(())
            });
        }
        _ => {}
    }
}

/// The IPC channel a Node parent forks with: `NODE_CHANNEL_FD`, one JSON message a line.
#[cfg(unix)]
fn watch_channel(env: &Env, listeners: Listeners) {
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::net::UnixStream;
    use tokio::io::{AsyncBufReadExt, BufReader};

    let Some(fd) = env
        .get("NODE_CHANNEL_FD")
        .and_then(|v| v.parse::<i32>().ok())
        .filter(|fd| *fd > 2)
    else {
        return;
    };
    // The parent opened the descriptor for this process, which is its one owner.
    #[allow(unsafe_code)]
    let owned = unsafe {
        if libc::fcntl(fd, libc::F_GETFD) < 0 {
            return;
        }
        OwnedFd::from_raw_fd(fd)
    };
    let socket = UnixStream::from(owned);
    if socket.set_nonblocking(true).is_err() {
        return;
    }
    let Ok(socket) = tokio::net::UnixStream::from_std(socket) else {
        return;
    };
    detach("shutdown-ipc", async move {
        let mut lines = BufReader::new(socket).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Ok(message) = parse(&line) {
                dispatch(&listeners, "message", &ProcEvent::Message(message));
            }
        }
        Ok(())
    });
}

/// Where the Rust supervisor says its pipe is (`gateway/daemon/system_windows.rs`).
#[cfg(windows)]
pub const SUPERVISOR_PIPE: &str = "STRADA_SUPERVISOR_PIPE";

/// The supervisor's pipe, one JSON message a line. The IPC channel of a Node parent is a named
/// pipe that only libuv frames, so a Node parent is not heard.
#[cfg(windows)]
fn watch_channel(env: &Env, listeners: Listeners) {
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::net::windows::named_pipe::ClientOptions;

    let Some(name) = env.get(SUPERVISOR_PIPE) else {
        return;
    };
    // Taken by an earlier child of this one, or gone with the supervisor: nothing to hear.
    let Ok(pipe) = ClientOptions::new().write(false).open(name) else {
        return;
    };
    detach("shutdown-ipc", async move {
        let mut lines = BufReader::new(pipe).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Ok(message) = parse(&line) {
                dispatch(&listeners, "message", &ProcEvent::Message(message));
            }
        }
        Ok(())
    });
}
