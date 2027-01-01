//! The machine's `fork` on Windows: the child with the inherited streams, in a job that ends it
//! when this process ends (as libuv keeps a forked child), and a named pipe where the Unix one
//! has its channel. A kill is `TerminateProcess`, which the child's exit reads as that signal.
//!
//! Only a child that is this program listens at the pipe; a `node` child gets none, so that it is
//! ended at once where the original would have asked it over its IPC channel.

use std::cell::{Cell, RefCell};
use std::os::windows::io::RawHandle;
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use sb_log::node_fs;
use sb_log::runtime_paths::Env;
use sb_rt::{Thrown, detach, set_immediate};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::TerminateProcess;

use super::{DaemonChild, DaemonListener, DaemonProcess, SHUTDOWN_IPC_MESSAGE};
use crate::core::shutdown_handlers::system::SUPERVISOR_PIPE;

/// This process: the `node` it forks with, and where its exit code goes.
pub struct SystemProcess {
    env: Env,
    /// Empty: the entry point is the program.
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
    /// The process's handle, which is good until `reaped`.
    handle: Cell<Option<RawHandle>>,
    /// Our end of the channel; closed once the child is gone.
    channel: RefCell<Option<Rc<NamedPipeServer>>>,
    reaped: Cell<bool>,
    /// The signal the child was ended with.
    killed: Cell<Option<&'static str>>,
    listener: DaemonListener,
}

impl DaemonChild for SystemChild {
    fn pid(&self) -> Option<i32> {
        self.pid
    }

    fn kill(&self, signal: &str) {
        let name = match signal {
            "SIGKILL" => "SIGKILL",
            _ => "SIGTERM",
        };
        if let Some(handle) = self.handle.get()
            && !self.reaped.get()
        {
            // SAFETY: the handle is our child's, which is not yet reaped.
            #[allow(unsafe_code)]
            if unsafe { TerminateProcess(handle as HANDLE, 1) } != 0 {
                self.killed.set(Some(name));
            }
        }
    }

    fn connected(&self) -> bool {
        self.channel.borrow().is_some()
    }

    fn send_shutdown(&self, done: Box<dyn FnOnce(bool)>) {
        let pipe = self.channel.borrow().clone();
        detach("daemon-send", async move {
            let sent = match &pipe {
                Some(pipe) => send(pipe).await,
                None => false,
            };
            done(!sent);
            Ok(())
        });
    }
}

/// Writes the message once the child has opened its end: Node holds a message until then.
async fn send(pipe: &NamedPipeServer) -> bool {
    set_immediate().await;
    if pipe.connect().await.is_err() {
        return false;
    }
    let line = format!("{SHUTDOWN_IPC_MESSAGE}\n");
    let mut left = line.as_bytes();
    while !left.is_empty() {
        if pipe.writable().await.is_err() {
            return false;
        }
        match pipe.try_write(left) {
            Ok(written) => left = left.get(written..).unwrap_or_default(),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => return false,
        }
    }
    true
}

/// The job that ends the children when this process ends. Their own children break away.
fn join_job(process: RawHandle) {
    static JOB: OnceLock<Option<usize>> = OnceLock::new();
    let job = JOB.get_or_init(|| {
        // SAFETY: the calls take a zeroed structure of their own type and the new job's handle.
        #[allow(unsafe_code)]
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_BREAKAWAY_OK
                | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK
                | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION
                | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).ok()?;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size,
            );
            Some(job as usize)
        }
    });
    if let Some(job) = job {
        // SAFETY: the job is never closed; the process handle is the new child's.
        #[allow(unsafe_code)]
        unsafe {
            AssignProcessToJobObject(*job as HANDLE, process as HANDLE);
        }
    }
}

/// A pipe of this process's own, for one child.
fn pipe() -> std::io::Result<(String, NamedPipeServer)> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let name = format!(
        r"\\.\pipe\strada-supervisor-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let server = ServerOptions::new()
        .first_pipe_instance(true)
        .max_instances(1)
        .reject_remote_clients(true)
        .access_inbound(false)
        .create(&name)?;
    Ok((name, server))
}

/// Whether `program` is Node, which frames its channel in a way only libuv reads.
fn is_node(program: &str) -> bool {
    std::path::Path::new(program)
        .file_stem()
        .is_some_and(|stem| stem.eq_ignore_ascii_case("node"))
}

fn spawn_child(
    program: &str,
    args: &[String],
    env: &Env,
) -> std::io::Result<(tokio::process::Child, Option<NamedPipeServer>)> {
    let mut command = tokio::process::Command::new(program);
    command.args(args).env_clear().envs(env);
    command.env_remove(SUPERVISOR_PIPE);
    let channel = if is_node(program) {
        None
    } else {
        let (name, server) = pipe()?;
        command.env(SUPERVISOR_PIPE, name);
        Some(server)
    };
    let child = command.spawn()?;
    Ok((child, channel))
}

impl DaemonProcess for SystemProcess {
    fn env(&self) -> Env {
        self.env.clone()
    }

    fn platform(&self) -> String {
        "win32".to_owned()
    }

    fn fork(
        &self,
        entry_point: &str,
        args: &[String],
        env: Env,
        listener: DaemonListener,
    ) -> Rc<dyn DaemonChild> {
        let (program, mut all) = if self.node.is_empty() {
            (entry_point, Vec::new())
        } else {
            let mut before = self.node_args.clone();
            before.push(entry_point.to_owned());
            (self.node.as_str(), before)
        };
        all.extend_from_slice(args);
        match spawn_child(program, &all, &env) {
            Ok((mut child, channel)) => {
                let raw = child.raw_handle();
                if let Some(raw) = raw {
                    join_job(raw);
                }
                let handle = Rc::new(SystemChild {
                    pid: child.id().and_then(|p| i32::try_from(p).ok()),
                    handle: Cell::new(raw),
                    channel: RefCell::new(channel.map(Rc::new)),
                    reaped: Cell::new(false),
                    killed: Cell::new(None),
                    listener,
                });
                let heard = handle.clone();
                detach("daemon-child", async move {
                    let status = child.wait().await.map_err(|e| Thrown(e.to_string()))?;
                    heard.reaped.set(true);
                    heard.channel.take();
                    let signal = heard.killed.get().map(str::to_owned);
                    let code = match signal {
                        Some(_) => None,
                        None => status.code().map(|code| i64::from(code.cast_unsigned())),
                    };
                    (heard.listener)(super::DaemonChildEvent::Exit { code, signal });
                    Ok(())
                });
                handle
            }
            Err(error) => {
                // A child that could not start says so later, and never exits.
                // A name found nowhere on PATH comes without a system error number.
                let reason = match error.kind() {
                    std::io::ErrorKind::NotFound => "ENOENT".to_owned(),
                    _ => node_fs::reason(&error),
                };
                let code = reason.split(':').next().unwrap_or_default();
                let message = format!("spawn {program} {code}");
                let handle = Rc::new(SystemChild {
                    pid: None,
                    handle: Cell::new(None),
                    channel: RefCell::new(None),
                    reaped: Cell::new(true),
                    killed: Cell::new(None),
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
        // Node on Windows is never sent a SIGTERM.
        if name != "SIGINT" {
            return;
        }
        // One listener throughout: with none, the system ends the process at a Ctrl+C.
        let Ok(mut interrupts) = tokio::signal::windows::ctrl_c() else {
            return;
        };
        detach("daemon-signal", async move {
            while interrupts.recv().await.is_some() {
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
