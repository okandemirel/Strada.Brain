//! The machine: `spawn` as libuv does it (`deps/uv/src/unix/process.c`). Each pipe is a socket
//! pair read by a thread of its own, another thread waits for the exit, and the child is reaped
//! on the spine, so that no signal goes to a pid that was given to somebody else.

use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use super::{Child, ExitStatus, Host, Listener, ProcError, SpawnSpec};

/// The machine this process runs on.
#[derive(Default)]
pub struct SystemHost {
    exec_path: Option<String>,
}

impl SystemHost {
    /// With the path of a Node executable, beside which the `npm` scripts are looked for on
    /// Windows. Without one, the path of this program.
    pub fn with_exec_path(exec_path: String) -> Self {
        SystemHost {
            exec_path: Some(exec_path),
        }
    }
}

impl Host for SystemHost {
    fn platform(&self) -> String {
        match std::env::consts::OS {
            "macos" => "darwin",
            "windows" => "win32",
            other => other,
        }
        .to_owned()
    }

    fn env(&self) -> Vec<(String, String)> {
        std::env::vars_os()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().into_owned(),
                    value.to_string_lossy().into_owned(),
                )
            })
            .collect()
    }

    fn exec_path(&self) -> String {
        self.exec_path.clone().unwrap_or_else(|| {
            std::env::current_exe()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
    }

    fn exists(&self, path: &str) -> bool {
        std::path::Path::new(path).exists()
    }

    fn now(&self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |since| since.as_millis() as f64)
    }

    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        unix::spawn(spec, listener)
    }

    fn kill(&self, pid: f64, signal: &str) -> bool {
        unix::kill(pid, signal)
    }
}

/// No Windows build yet: nothing is spawned. To solve before one.
#[cfg(not(unix))]
mod unix {
    use super::*;

    pub(super) fn spawn(spec: SpawnSpec, _listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        Err(ProcError::System {
            message: format!("spawn {} ENOSYS", spec.file),
            code: "ENOSYS".to_owned(),
        })
    }

    pub(super) fn kill(_pid: f64, _signal: &str) -> bool {
        false
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod unix {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::ffi::CString;
    use std::future::poll_fn;
    use std::io::{self, Read};
    use std::net::Shutdown;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Command, Stdio as ProcessStdio};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::task::{Poll, Waker};

    use super::*;
    use crate::host::{ChildEvent, Stdio};

    /// What a thread saw.
    enum Seen {
        Data(bool, Vec<u8>),
        End(bool),
        Exited,
    }

    #[derive(Default)]
    struct Queue {
        seen: VecDeque<Seen>,
        waker: Option<Waker>,
    }

    type Inbox = Arc<Mutex<Queue>>;

    fn send(inbox: &Inbox, seen: Seen) {
        let waker = {
            let mut queue = inbox.lock().unwrap_or_else(PoisonError::into_inner);
            queue.seen.push_back(seen);
            queue.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// The next one, and whether more wait behind it.
    async fn receive(inbox: &Inbox) -> (Seen, bool) {
        poll_fn(|cx| {
            let mut queue = inbox.lock().unwrap_or_else(PoisonError::into_inner);
            match queue.seen.pop_front() {
                Some(seen) => Poll::Ready((seen, !queue.seen.is_empty())),
                None => {
                    queue.waker = Some(cx.waker().clone());
                    Poll::Pending
                }
            }
        })
        .await
    }

    fn signal_number(name: &str) -> Option<libc::c_int> {
        SIGNALS
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, number)| *number)
    }

    fn signal_name(number: libc::c_int) -> String {
        SIGNALS
            .iter()
            .find(|(_, known)| *known == number)
            .map_or_else(|| format!("SIG{number}"), |(name, _)| (*name).to_owned())
    }

    const SIGNALS: &[(&str, libc::c_int)] = &[
        ("SIGHUP", libc::SIGHUP),
        ("SIGINT", libc::SIGINT),
        ("SIGQUIT", libc::SIGQUIT),
        ("SIGILL", libc::SIGILL),
        ("SIGTRAP", libc::SIGTRAP),
        ("SIGABRT", libc::SIGABRT),
        ("SIGBUS", libc::SIGBUS),
        ("SIGFPE", libc::SIGFPE),
        ("SIGKILL", libc::SIGKILL),
        ("SIGUSR1", libc::SIGUSR1),
        ("SIGSEGV", libc::SIGSEGV),
        ("SIGUSR2", libc::SIGUSR2),
        ("SIGPIPE", libc::SIGPIPE),
        ("SIGALRM", libc::SIGALRM),
        ("SIGTERM", libc::SIGTERM),
        ("SIGCHLD", libc::SIGCHLD),
        ("SIGCONT", libc::SIGCONT),
        ("SIGSTOP", libc::SIGSTOP),
        ("SIGTSTP", libc::SIGTSTP),
        ("SIGTTIN", libc::SIGTTIN),
        ("SIGTTOU", libc::SIGTTOU),
        ("SIGURG", libc::SIGURG),
        ("SIGXCPU", libc::SIGXCPU),
        ("SIGXFSZ", libc::SIGXFSZ),
        ("SIGVTALRM", libc::SIGVTALRM),
        ("SIGPROF", libc::SIGPROF),
        ("SIGWINCH", libc::SIGWINCH),
        ("SIGIO", libc::SIGIO),
        ("SIGSYS", libc::SIGSYS),
    ];

    /// The name of an errno, and how libuv words it.
    fn errno_name(errno: i32) -> String {
        let name = match errno {
            libc::E2BIG => "E2BIG",
            libc::EACCES => "EACCES",
            libc::EAGAIN => "EAGAIN",
            libc::EBADF => "EBADF",
            libc::EBUSY => "EBUSY",
            libc::EFAULT => "EFAULT",
            libc::EINVAL => "EINVAL",
            libc::EIO => "EIO",
            libc::EISDIR => "EISDIR",
            libc::ELOOP => "ELOOP",
            libc::EMFILE => "EMFILE",
            libc::ENAMETOOLONG => "ENAMETOOLONG",
            libc::ENFILE => "ENFILE",
            libc::ENODEV => "ENODEV",
            libc::ENOENT => "ENOENT",
            libc::ENOMEM => "ENOMEM",
            libc::ENOSPC => "ENOSPC",
            libc::ENOSYS => "ENOSYS",
            libc::ENOTDIR => "ENOTDIR",
            libc::ENXIO => "ENXIO",
            libc::EPERM => "EPERM",
            libc::EROFS => "EROFS",
            libc::ETXTBSY => "ETXTBSY",
            _ => return format!("Unknown system error {}", -errno),
        };
        name.to_owned()
    }

    #[cfg(target_vendor = "apple")]
    unsafe fn set_environ(envp: *const *const libc::c_char) {
        // SAFETY: the pointer is the program's environment block.
        unsafe { *libc::_NSGetEnviron() = envp.cast_mut().cast() };
    }

    #[cfg(not(target_vendor = "apple"))]
    unsafe fn set_environ(envp: *const *const libc::c_char) {
        unsafe extern "C" {
            static mut environ: *const *const libc::c_char;
        }
        // SAFETY: called in the child between fork and exec, which has one thread.
        unsafe { environ = envp };
    }

    /// Strings and the null-terminated array of pointers to them, made before the fork.
    struct Block {
        _strings: Vec<CString>,
        /// Addresses, as a pointer is not `Send`.
        pointers: Vec<usize>,
    }

    impl Block {
        fn new(strings: impl Iterator<Item = String>) -> io::Result<Block> {
            let strings = strings
                .map(|s| CString::new(s).map_err(io::Error::other))
                .collect::<io::Result<Vec<_>>>()?;
            let mut pointers: Vec<usize> = strings.iter().map(|s| s.as_ptr() as usize).collect();
            pointers.push(0);
            Ok(Block {
                _strings: strings,
                pointers,
            })
        }

        fn as_ptr(&self) -> *const *const libc::c_char {
            self.pointers.as_ptr().cast()
        }
    }

    /// The command, and the parent's ends of its pipes.
    struct Started {
        child: std::process::Child,
        stdin: Option<UnixStream>,
        stdout: Option<UnixStream>,
        stderr: Option<UnixStream>,
    }

    fn start(spec: &SpawnSpec) -> io::Result<Started> {
        let mut command = Command::new(&spec.file);
        if let Some(cwd) = &spec.cwd {
            command.current_dir(cwd);
        }
        let pipe = |wanted: bool| -> io::Result<(Option<UnixStream>, ProcessStdio)> {
            if !wanted {
                return Ok((None, ProcessStdio::null()));
            }
            let (ours, theirs) = UnixStream::pair()?;
            Ok((Some(ours), ProcessStdio::from(OwnedFd::from(theirs))))
        };
        let (stdin, child_stdin) = pipe(spec.stdio == Stdio::All)?;
        let (stdout, child_stdout) = pipe(spec.stdio != Stdio::Ignore)?;
        let (stderr, child_stderr) = pipe(spec.stdio != Stdio::Ignore)?;
        command
            .stdin(child_stdin)
            .stdout(child_stdout)
            .stderr(child_stderr);

        let file = Block::new(std::iter::once(spec.file.clone()))?;
        let argv = Block::new(std::iter::once(spec.file.clone()).chain(spec.args.iter().cloned()))?;
        let envp = match &spec.env {
            Some(env) => Some(Block::new(
                env.iter().map(|(key, value)| format!("{key}={value}")),
            )?),
            None => None,
        };
        let detached = spec.detached;
        let exec = move || {
            // SAFETY: only async-signal-safe calls, on memory made before the fork.
            unsafe {
                for signal in 1..32 {
                    if signal != libc::SIGKILL && signal != libc::SIGSTOP {
                        libc::signal(signal, libc::SIG_DFL);
                    }
                }
                if detached {
                    libc::setsid();
                }
                if let Some(envp) = &envp {
                    set_environ(envp.as_ptr());
                }
                // `execvp` looks along the `PATH` of the child's environment, as libuv's does.
                libc::execvp(file.as_ptr().read(), argv.as_ptr());
            }
            Err(io::Error::last_os_error())
        };
        // SAFETY: the closure keeps to what a forked child may do.
        unsafe {
            command.pre_exec(exec);
        }
        let child = command.spawn()?;
        Ok(Started {
            child,
            stdin,
            stdout,
            stderr,
        })
    }

    fn read(mut stream: UnixStream, is_stderr: bool, inbox: Inbox) {
        std::thread::spawn(move || {
            let mut buffer = vec![0_u8; 65_536];
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => send(
                        &inbox,
                        Seen::Data(is_stderr, buffer.get(..n).unwrap_or_default().to_vec()),
                    ),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            send(&inbox, Seen::End(is_stderr));
        });
    }

    /// Waits for the exit and leaves the child unreaped.
    fn watch(pid: u32, inbox: Inbox) {
        std::thread::spawn(move || {
            loop {
                // SAFETY: `info` is written by the call; all zeroes is a valid value of it.
                let failed = unsafe {
                    let mut info: libc::siginfo_t = std::mem::zeroed();
                    libc::waitid(
                        libc::P_PID,
                        pid as libc::id_t,
                        &raw mut info,
                        libc::WEXITED | libc::WNOWAIT,
                    ) != 0
                };
                if !failed || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                    break;
                }
            }
            send(&inbox, Seen::Exited);
        });
    }

    #[derive(Default)]
    struct SystemChild {
        pid: Option<i32>,
        /// Taken when it is reaped.
        child: RefCell<Option<std::process::Child>>,
        stdin: RefCell<Option<UnixStream>>,
        outputs: Vec<UnixStream>,
        destroyed: Cell<bool>,
    }

    impl Child for SystemChild {
        fn pid(&self) -> Option<i32> {
            self.pid
        }

        fn kill(&self, signal: &str) -> bool {
            let number = signal_number(&signal.to_ascii_uppercase());
            match (self.child.borrow().is_some(), self.pid, number) {
                // SAFETY: the pid is our unreaped child's.
                (true, Some(pid), Some(number)) => unsafe { libc::kill(pid, number) == 0 },
                _ => false,
            }
        }

        fn destroy_output(&self) {
            self.destroyed.set(true);
            for stream in &self.outputs {
                // Fails only for a stream that is closed already.
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
    }

    impl SystemChild {
        fn reap(&self) -> ExitStatus {
            // Node destroys the child's stdin when it exits.
            drop(self.stdin.take());
            let status = self.child.take().and_then(|mut child| child.wait().ok());
            status.map_or_else(ExitStatus::default, |status| ExitStatus {
                code: status.code(),
                signal: status.signal().map(signal_name),
            })
        }
    }

    pub(super) fn spawn(spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        let started = match start(&spec) {
            Ok(started) => started,
            Err(error) => return failed(&spec, &error, listener),
        };
        let pid = started.child.id();
        let inbox = Inbox::default();
        let mut outputs = Vec::new();
        let mut open = 0;
        for (stream, is_stderr) in [(started.stdout, false), (started.stderr, true)] {
            let Some(stream) = stream else { continue };
            if let Ok(kept) = stream.try_clone() {
                outputs.push(kept);
            }
            open += 1;
            read(stream, is_stderr, inbox.clone());
        }
        watch(pid, inbox.clone());
        let child = Rc::new(SystemChild {
            pid: i32::try_from(pid).ok(),
            child: RefCell::new(Some(started.child)),
            stdin: RefCell::new(started.stdin),
            outputs,
            destroyed: Cell::new(false),
        });
        let held = child.clone();
        sb_rt::detach("child", async move {
            // Nothing is delivered inside the call that spawned.
            sb_rt::yield_now().await;
            let mut exit = None;
            while open > 0 || exit.is_none() {
                let (seen, more) = receive(&inbox).await;
                match seen {
                    Seen::Data(_, _) if held.destroyed.get() => {}
                    Seen::Data(false, chunk) => listener(ChildEvent::Stdout(chunk)),
                    Seen::Data(true, chunk) => listener(ChildEvent::Stderr(chunk)),
                    Seen::End(is_stderr) => {
                        open -= 1;
                        if !held.destroyed.get() {
                            listener(if is_stderr {
                                ChildEvent::StderrEnd
                            } else {
                                ChildEvent::StdoutEnd
                            });
                        }
                    }
                    Seen::Exited => {
                        let status = held.reap();
                        exit = Some(status.clone());
                        listener(ChildEvent::Exit(status));
                    }
                }
                // Each is a turn of its own, as a callback of the loop is.
                if more {
                    sb_rt::set_immediate().await;
                }
            }
            listener(ChildEvent::Close(exit.unwrap_or_default()));
            Ok(())
        });
        Ok(child)
    }

    /// What Node does with a failed `uv_spawn`: a few errors are reported on the child, the
    /// rest are thrown.
    fn failed(
        spec: &SpawnSpec,
        error: &io::Error,
        listener: Listener,
    ) -> Result<Rc<dyn Child>, ProcError> {
        let errno = error.raw_os_error().unwrap_or(libc::EINVAL);
        let code = errno_name(errno);
        let reported = [
            libc::EACCES,
            libc::EAGAIN,
            libc::EMFILE,
            libc::ENFILE,
            libc::ENOENT,
        ]
        .contains(&errno);
        if !reported {
            return Err(ProcError::System {
                message: format!("spawn {code}"),
                code,
            });
        }
        let message = format!("spawn {} {code}", spec.file);
        sb_rt::detach("child", async move {
            sb_rt::yield_now().await;
            listener(ChildEvent::Error(ProcError::System { message, code }));
            listener(ChildEvent::Close(ExitStatus {
                code: Some(-errno),
                signal: None,
            }));
            Ok(())
        });
        Ok(Rc::new(SystemChild::default()))
    }

    pub(super) fn kill(pid: f64, signal: &str) -> bool {
        let signal = if signal.is_empty() { "SIGTERM" } else { signal };
        match signal_number(signal) {
            // SAFETY: sending a signal touches no memory.
            Some(number) if pid == f64::from(pid as i32) => unsafe {
                libc::kill(pid as i32, number) == 0
            },
            _ => false,
        }
    }
}
