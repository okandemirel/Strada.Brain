//! The machine: `spawn` as libuv does it (`deps/uv/src/unix/process.c`). The pipes are socket
//! pairs read on the spine, so a command that writes faster than it is heard waits, and the child
//! is reaped there too, so that no signal goes to a pid that was given to somebody else.

use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use super::windows as os;
use super::{Child, Host, Listener, ProcError, SpawnSpec};
#[cfg(unix)]
use unix as os;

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
        process_env()
    }

    fn exec_path(&self) -> String {
        self.exec_path.clone().unwrap_or_else(|| {
            std::env::current_exe()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
    }

    fn exists(&self, path: &str) -> bool {
        // libuv on Windows asks for the attributes of the path itself: a link that leads nowhere
        // exists there.
        let path = sb_js::path::named(path);
        if cfg!(windows) {
            std::fs::symlink_metadata(path).is_ok()
        } else {
            std::fs::metadata(path).is_ok()
        }
    }

    fn now(&self) -> f64 {
        sb_js::test_clock::wall(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0.0, |since| since.as_millis() as f64),
        )
    }

    fn spawn(&self, spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        os::spawn(spec, listener)
    }

    fn kill(&self, pid: f64, signal: &str) -> bool {
        os::kill(pid, signal)
    }
}

/// `process.env`: a name that stands there twice has its first value.
pub(super) fn process_env() -> Vec<(String, String)> {
    let mut seen = std::collections::HashSet::new();
    env_block()
        // Windows keeps the working directory of each drive under a name that begins with `=`.
        .filter(|(key, _)| !(cfg!(windows) && key.starts_with('=')))
        .filter(|(key, _)| seen.insert(key.clone()))
        .collect()
}

/// The environment block, as text: bytes that are not UTF-8 become U+FFFD.
fn env_block() -> impl Iterator<Item = (String, String)> {
    sb_log::runtime_paths::env_vars()
        .into_iter()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod unix {
    use std::cell::{Cell, RefCell};
    use std::ffi::CString;
    use std::future::poll_fn;
    use std::io;
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::pin::{Pin, pin};
    use std::process::{Command, Stdio as ProcessStdio};
    use std::rc::Rc;
    use std::task::{Context, Poll, Waker};

    use tokio::io::{AsyncRead, ReadBuf};

    use super::{Child, Listener, ProcError, SpawnSpec, env_block};
    use crate::host::{ChildEvent, ExitStatus, Stdio};

    fn signal_number(name: &str) -> Option<libc::c_int> {
        SIGNALS
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, number)| *number)
    }

    /// `None` for a number Node has no name for.
    fn signal_name(number: libc::c_int) -> Option<String> {
        SIGNALS
            .iter()
            .find(|(_, known)| *known == number)
            .map(|(name, _)| (*name).to_owned())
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
        #[cfg(target_os = "linux")]
        ("SIGSTKFLT", libc::SIGSTKFLT),
        #[cfg(target_os = "linux")]
        ("SIGPWR", libc::SIGPWR),
        #[cfg(target_vendor = "apple")]
        ("SIGINFO", libc::SIGINFO),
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
            libc::ENOEXEC => "ENOEXEC",
            libc::ENOMEM => "ENOMEM",
            libc::ENOSPC => "ENOSPC",
            libc::ENOSYS => "ENOSYS",
            libc::ENOTDIR => "ENOTDIR",
            libc::ENXIO => "ENXIO",
            libc::EOVERFLOW => "EOVERFLOW",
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

    /// `execvp` looks along the `PATH` of the child's environment, as libuv does on Linux.
    #[cfg(not(target_vendor = "apple"))]
    struct Program(Block);

    #[cfg(not(target_vendor = "apple"))]
    impl Program {
        fn new(file: &str, _env: &[(String, String)]) -> io::Result<Program> {
            Block::new(std::iter::once(file.to_owned())).map(Program)
        }

        /// # Safety
        /// In the child between fork and exec, with its environment set.
        unsafe fn exec(&self, argv: &Block) -> io::Error {
            // SAFETY: both hold null-terminated strings and arrays.
            unsafe { libc::execvp(self.0.as_ptr().read(), argv.as_ptr()) };
            io::Error::last_os_error()
        }
    }

    /// libuv looks along `PATH` itself on macOS (`uv__spawn_resolve_and_spawn`), and there no
    /// shell takes a file that is not a program.
    #[cfg(target_vendor = "apple")]
    struct Program(Vec<CString>);

    #[cfg(target_vendor = "apple")]
    impl Program {
        fn new(file: &str, env: &[(String, String)]) -> io::Result<Program> {
            let places = if file.contains('/') {
                vec![file.to_owned()]
            } else {
                // `NAME_MAX`, which counts bytes.
                #[allow(clippy::disallowed_methods)]
                let length = file.len();
                if length > 255 {
                    return Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG));
                }
                env.iter()
                    .find(|(key, _)| key == "PATH")
                    .map_or("/usr/bin:/bin", |(_, path)| path)
                    .split(':')
                    .map(|folder| match folder {
                        "" => file.to_owned(),
                        folder => format!("{folder}/{file}"),
                    })
                    .collect()
            };
            let places = places
                .into_iter()
                .map(|place| CString::new(place).map_err(io::Error::other));
            places.collect::<io::Result<_>>().map(Program)
        }

        /// # Safety
        /// In the child between fork and exec, with its environment set.
        unsafe fn exec(&self, argv: &Block) -> io::Error {
            let mut denied = false;
            let mut errno = libc::ENOENT;
            for place in &self.0 {
                // SAFETY: both hold null-terminated strings and arrays.
                unsafe { libc::execv(place.as_ptr(), argv.as_ptr()) };
                errno = io::Error::last_os_error().raw_os_error().unwrap_or(errno);
                match errno {
                    libc::EACCES => denied = true,
                    libc::ENOENT | libc::ENOTDIR => {}
                    _ => return io::Error::from_raw_os_error(errno),
                }
            }
            io::Error::from_raw_os_error(if denied { libc::EACCES } else { errno })
        }
    }

    /// The command, and the parent's ends of its pipes.
    struct Started {
        child: tokio::process::Child,
        stdin: Option<UnixStream>,
        outputs: [Output; 2],
    }

    /// The 64 KiB libuv gives each end of a pipe, which decide how far a command gets ahead.
    fn small_buffers(end: &UnixStream) {
        let size: libc::c_int = 64 * 1024;
        for option in [libc::SO_RCVBUF, libc::SO_SNDBUF] {
            // SAFETY: the call reads one `c_int` during the call. A refusal changes nothing.
            unsafe {
                libc::setsockopt(
                    end.as_raw_fd(),
                    libc::SOL_SOCKET,
                    option,
                    (&raw const size).cast(),
                    size_of::<libc::c_int>() as libc::socklen_t,
                );
            }
        }
    }

    /// The parent's end of an output, readable on the spine.
    fn listened(stream: Option<UnixStream>) -> io::Result<Output> {
        let Some(stream) = stream else {
            return Ok(Output::default());
        };
        stream.set_nonblocking(true)?;
        Ok(RefCell::new(Some(tokio::net::UnixStream::from_std(
            stream,
        )?)))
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
            for end in [&ours, &theirs] {
                small_buffers(end);
            }
            Ok((Some(ours), ProcessStdio::from(OwnedFd::from(theirs))))
        };
        let (stdin, child_stdin) = pipe(spec.stdio == Stdio::All)?;
        let (stdout, child_stdout) = pipe(spec.stdio != Stdio::Ignore)?;
        let (stderr, child_stderr) = pipe(spec.stdio != Stdio::Ignore)?;
        command
            .stdin(child_stdin)
            .stdout(child_stdout)
            .stderr(child_stderr);

        let argv = Block::new(std::iter::once(spec.file.clone()).chain(spec.args.iter().cloned()))?;
        let env = match &spec.env {
            Some(env) => env.clone(),
            None => env_block().collect(),
        };
        let program = Program::new(&spec.file, &env)?;
        let envp = Block::new(env.iter().map(|(key, value)| format!("{key}={value}")))?;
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
                set_environ(envp.as_ptr());
                Err(program.exec(&argv))
            }
        };
        // SAFETY: the closure keeps to what a forked child may do.
        unsafe {
            command.pre_exec(exec);
        }
        let outputs = [listened(stdout)?, listened(stderr)?];
        let child = tokio::process::Command::from(command).spawn()?;
        Ok(Started {
            child,
            stdin,
            outputs,
        })
    }

    /// Reads of one pipe before the rest of the loop has its turn (`uv__read`).
    const READS: usize = 32;

    /// What a stream nobody reads takes in advance (`highWaterMark`).
    const AHEAD: usize = 64 * 1024;

    /// An output, while it is open.
    type Output = RefCell<Option<tokio::net::UnixStream>>;

    struct SystemChild {
        pid: Option<i32>,
        listener: Listener,
        /// Taken when it is reaped.
        child: RefCell<Option<tokio::process::Child>>,
        stdin: RefCell<Option<UnixStream>>,
        outputs: [Output; 2],
        /// Set for an output nobody takes: how much of it was read all the same.
        ahead: Cell<[Option<usize>; 2]>,
        exit: RefCell<Option<ExitStatus>>,
        has_output: bool,
        /// Who waits for the pipes and the exit.
        waiting: Cell<Option<Waker>>,
    }

    impl Child for SystemChild {
        fn pid(&self) -> Option<i32> {
            self.pid
        }

        fn kill(&self, signal: &str) -> bool {
            let number = signal_number(&signal.to_ascii_uppercase());
            let (true, Some(pid), Some(number)) = (self.child.borrow().is_some(), self.pid, number)
            else {
                return false;
            };
            // SAFETY: the pid is our unreaped child's.
            if unsafe { libc::kill(pid, number) } == 0 {
                return true;
            }
            let errno = io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or_default();
            if errno != libc::ESRCH {
                let code = errno_name(errno);
                (self.listener)(ChildEvent::Error(ProcError::System {
                    message: format!("kill {code}"),
                    code,
                }));
            }
            false
        }

        fn has_output(&self) -> bool {
            self.has_output
        }

        fn destroy_output(&self) {
            for output in &self.outputs {
                drop(output.take());
            }
            if let Some(waker) = self.waiting.take() {
                waker.wake();
            }
        }

        fn leave_output(&self) {
            self.ahead.set([Some(0); 2]);
        }

        fn leave_stderr(&self) {
            let [stdout, _] = self.ahead.get();
            self.ahead.set([stdout, Some(0)]);
        }
    }

    impl SystemChild {
        /// Hears what has come, as one pass of libuv over its handles does: the pipes, then the
        /// exit. Ready once both are over, with false when a pipe may hold more.
        fn hear(&self, cx: &mut Context<'_>, buffer: &mut [u8]) -> Poll<bool> {
            self.waiting.set(Some(cx.waker().clone()));
            let mut more = false;
            for (output, is_stderr) in self.outputs.iter().zip([false, true]) {
                let mut reads = 0;
                while self.takes(is_stderr)
                    && let Poll::Ready(chunk) = read(output, cx, buffer)
                {
                    let mut ahead = self.ahead.get();
                    if let Some(read) = &mut ahead[usize::from(is_stderr)] {
                        *read += chunk.len();
                    }
                    self.ahead.set(ahead);
                    let ended = chunk.is_empty();
                    (self.listener)(match (is_stderr, ended) {
                        (false, false) => ChildEvent::Stdout(chunk),
                        (true, false) => ChildEvent::Stderr(chunk),
                        (false, true) => ChildEvent::StdoutEnd,
                        (true, true) => ChildEvent::StderrEnd,
                    });
                    reads += 1;
                    if reads == READS {
                        more = true;
                        break;
                    }
                }
            }
            if let Poll::Ready(status) = self.reap(cx) {
                *self.exit.borrow_mut() = Some(status.clone());
                // Node lets the outputs flow then.
                more |= self.ahead.take() != [None; 2];
                (self.listener)(ChildEvent::Exit(status));
            }
            let open = self.outputs.iter().any(|output| output.borrow().is_some());
            if self.exit.borrow().is_some() && !open {
                Poll::Ready(true)
            } else if more {
                Poll::Ready(false)
            } else {
                Poll::Pending
            }
        }

        fn takes(&self, is_stderr: bool) -> bool {
            self.ahead.get()[usize::from(is_stderr)].is_none_or(|ahead| ahead < AHEAD)
        }

        fn reap(&self, cx: &mut Context<'_>) -> Poll<ExitStatus> {
            let mut child = self.child.borrow_mut();
            let Some(running) = &mut *child else {
                return Poll::Pending;
            };
            let Poll::Ready(status) = pin!(running.wait()).poll(cx) else {
                return Poll::Pending;
            };
            drop(child.take());
            // Node destroys the child's stdin when it exits.
            drop(self.stdin.take());
            Poll::Ready(status.map_or_else(
                |_| ExitStatus::default(),
                |status| match status.signal() {
                    Some(number) => match signal_name(number) {
                        Some(name) => ExitStatus {
                            code: None,
                            signal: Some(name),
                        },
                        // What libuv gives beside a signal, which stands for want of a name.
                        None => ExitStatus {
                            code: Some(0),
                            signal: None,
                        },
                    },
                    None => ExitStatus {
                        code: status.code().map(i64::from),
                        signal: None,
                    },
                },
            ))
        }
    }

    /// The next chunk of an open pipe. An empty one is its end, which closes it.
    fn read(output: &Output, cx: &mut Context<'_>, buffer: &mut [u8]) -> Poll<Vec<u8>> {
        let mut output = output.borrow_mut();
        let Some(stream) = &mut *output else {
            return Poll::Pending;
        };
        let mut chunk = ReadBuf::new(buffer);
        // A failed read ends the stream as well.
        if Pin::new(stream).poll_read(cx, &mut chunk).is_pending() {
            return Poll::Pending;
        }
        if chunk.filled().is_empty() {
            drop(output.take());
        }
        Poll::Ready(chunk.filled().to_vec())
    }

    pub(super) fn spawn(spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
        let started = match start(&spec) {
            Ok(started) => started,
            Err(error) => return failed(&spec, &error, listener),
        };
        let child = Rc::new(SystemChild {
            pid: started.child.id().and_then(|pid| i32::try_from(pid).ok()),
            listener: listener.clone(),
            child: RefCell::new(Some(started.child)),
            stdin: RefCell::new(started.stdin),
            outputs: started.outputs,
            ahead: Cell::default(),
            exit: RefCell::default(),
            has_output: spec.stdio != Stdio::Ignore,
            waiting: Cell::default(),
        });
        let held = child.clone();
        sb_rt::detach("child", async move {
            // Nothing is delivered inside the call that spawned.
            sb_rt::yield_now().await;
            let mut buffer = vec![0_u8; 65_536];
            while !poll_fn(|cx| held.hear(cx, &mut buffer)).await {
                sb_rt::set_immediate().await;
            }
            let status = held.exit.borrow().clone();
            listener(ChildEvent::Close(status.unwrap_or_default()));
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
        let child = SystemChild {
            pid: None,
            listener: listener.clone(),
            child: RefCell::default(),
            stdin: RefCell::default(),
            outputs: Default::default(),
            ahead: Cell::default(),
            exit: RefCell::default(),
            has_output: spec.stdio != Stdio::Ignore
                && ![libc::EMFILE, libc::ENFILE].contains(&errno),
            waiting: Cell::default(),
        };
        sb_rt::detach("child", async move {
            sb_rt::next_tick().await;
            listener(ChildEvent::Error(ProcError::System { message, code }));
            listener(ChildEvent::Close(ExitStatus {
                code: Some(i64::from(-errno)),
                signal: None,
            }));
            Ok(())
        });
        Ok(Rc::new(child))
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
