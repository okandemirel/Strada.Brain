//! `spawn` and `process.kill` on Windows as libuv does them (`deps/uv/src/win/process.c`), with
//! what Node adds (`src/process_wrap.cc`). The parent's ends of the pipes are overlapped and are
//! read on the spine, so a command that writes faster than it is heard waits, as on POSIX.

#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::future::poll_fn;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::task::{Context, Poll, Waker};

use tokio::io::{AsyncRead, ReadBuf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    STILL_ACTIVE, TRUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GetFileAttributesW, GetShortPathNameW, INVALID_FILE_ATTRIBUTES, OPEN_EXISTING,
    PIPE_ACCESS_INBOUND, PIPE_ACCESS_OUTBOUND,
};
use windows_sys::Win32::System::Environment::NeedCurrentDirectoryForExePathW;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
    CreateProcessW, DETACHED_PROCESS, GetCurrentProcess, GetExitCodeProcess, INFINITE,
    PROCESS_INFORMATION, ResumeThread, STARTF_USESHOWWINDOW, STARTF_USESTDHANDLES, STARTUPINFOW,
    TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWDEFAULT};

use super::win_spawn::{command_line, path_of, program_env, search_path};
use super::{Child, ChildEvent, ExitStatus, Listener, ProcError, SpawnSpec, Stdio};

/// `os.constants.signals` of Windows.
const SIGNALS: &[(&str, i32)] = &[
    ("SIGHUP", 1),
    ("SIGINT", 2),
    ("SIGILL", 4),
    ("SIGABRT", 22),
    ("SIGFPE", 8),
    ("SIGKILL", 9),
    ("SIGSEGV", 11),
    ("SIGTERM", 15),
    ("SIGBREAK", 21),
    ("SIGWINCH", 28),
    ("SIGQUIT", 3),
];

fn signal_number(name: &str) -> Option<i32> {
    SIGNALS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, number)| *number)
}

fn signal_name(number: i32) -> Option<String> {
    SIGNALS
        .iter()
        .find(|(_, known)| *known == number)
        .map(|(name, _)| (*name).to_owned())
}

/// The number libuv gives a failure on Windows, for those Node reports on the child.
fn uv_number(code: &str) -> i64 {
    match code {
        "EACCES" => -4092,
        "EAGAIN" => -4088,
        "EMFILE" => -4066,
        "ENFILE" => -4061,
        "ENOENT" => -4058,
        _ => -4071,
    }
}

fn wide(text: &str) -> Vec<u16> {
    std::ffi::OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// The name of the failure the last call left.
fn last_error() -> &'static str {
    // SAFETY: reads this thread's last error.
    sb_log::node_fs::code_of_win32(unsafe { GetLastError() } as i32)
}

fn owned(handle: HANDLE) -> Result<OwnedHandle, &'static str> {
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return Err(last_error());
    }
    // SAFETY: a handle that was just opened and that nothing else holds.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn inheritable() -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: TRUE,
    }
}

/// A pipe: the parent's end, and the one the child inherits. `child_reads` is its stdin.
fn pipe(child_reads: bool) -> Result<(NamedPipeClient, OwnedHandle), &'static str> {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let security = inheritable();
    loop {
        let name = format!(
            r"\\.\pipe\uv\{}-{}",
            SERIAL.fetch_add(1, Ordering::Relaxed),
            std::process::id()
        );
        let access = if child_reads {
            PIPE_ACCESS_INBOUND
        } else {
            PIPE_ACCESS_OUTBOUND
        };
        // SAFETY: the name is null-terminated and the attributes live across the call.
        let server = unsafe {
            CreateNamedPipeW(
                wide(&name).as_ptr(),
                access,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                65536,
                65536,
                0,
                &raw const security,
            )
        };
        let server = match owned(server) {
            Ok(server) => server,
            // Somebody has the name.
            Err("EACCES" | "EBUSY") => continue,
            Err(code) => return Err(code),
        };
        let parent = ClientOptions::new()
            .read(!child_reads)
            .write(child_reads)
            .open(&name)
            .map_err(|e| sb_log::node_fs::code(&e))?;
        return Ok((parent, server));
    }
}

/// `NUL`, for a stream that is ignored.
fn nul(child_reads: bool) -> Result<OwnedHandle, &'static str> {
    let security = inheritable();
    let access = if child_reads {
        FILE_GENERIC_READ
    } else {
        FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES
    };
    // SAFETY: the name is null-terminated and the attributes live across the call.
    owned(unsafe {
        CreateFileW(
            wide("NUL").as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &raw const security,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    })
}

/// The job every child that is not detached joins: it ends them when this process ends. Their own
/// children break away.
fn assign_to_job(process: HANDLE) {
    static JOB: OnceLock<Option<usize>> = OnceLock::new();
    let job = JOB.get_or_init(|| {
        // SAFETY: the calls take a zeroed structure of their own type and the new job's handle.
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
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            AssignProcessToJobObject(job, GetCurrentProcess());
            Some(job as usize)
        }
    });
    if let Some(job) = job {
        // SAFETY: the job is never closed; the process handle is the new child's.
        unsafe {
            AssignProcessToJobObject(*job as HANDLE, process);
        }
    }
}

fn is_file(path: &str) -> bool {
    // SAFETY: the path is null-terminated.
    let attributes = unsafe { GetFileAttributesW(wide(path).as_ptr()) };
    attributes != INVALID_FILE_ATTRIBUTES && attributes & FILE_ATTRIBUTE_DIRECTORY == 0
}

/// A `std::process::Command` of the program Node would start for `file`, `path` being the
/// child's `PATH`. `std` alone looks beside this program and in the system's folder before the
/// `PATH`, never in the working directory, and for `.exe` only.
///
/// # Errors
///
/// `ENOENT` where Node finds none.
pub fn std_command(
    file: &str,
    cwd: Option<&str>,
    path: Option<&str>,
) -> io::Result<std::process::Command> {
    let cwd = match cwd {
        Some(cwd) => cwd.to_owned(),
        None => std::env::current_dir()?.to_string_lossy().into_owned(),
    };
    // SAFETY: the name is an empty null-terminated string.
    let look_in_cwd = unsafe { NeedCurrentDirectoryForExePathW(wide("").as_ptr()) } != 0;
    let look = |look_in_cwd| search_path(file, &cwd, path, look_in_cwd, &is_file);
    let found = look(look_in_cwd).ok_or_else(|| sb_log::node_fs::node_error("ENOENT"))?;
    // `std` finds an `.exe` on a `PATH` it is given, and the child then sees the name it was
    // called by.
    let name = found.rsplit('\\').next().unwrap_or_default();
    let finds = match file.contains('.') {
        true => name == file && file.to_ascii_lowercase().ends_with(".exe"),
        false => name.strip_suffix(".exe") == Some(file),
    };
    let by_name = finds && Some(&found) == look(false).as_ref();
    let mut command = std::process::Command::new(if by_name { file } else { &found });
    if by_name && let Some(path) = path {
        command.env("PATH", path);
    }
    Ok(command)
}

/// `cwd`, in its short form where it is too long for `CreateProcessW`.
fn working_directory(spec: &SpawnSpec) -> Result<String, &'static str> {
    let cwd = match &spec.cwd {
        Some(cwd) => cwd.clone(),
        None => std::env::current_dir()
            .map_err(|e| sb_log::node_fs::code(&e))?
            .to_string_lossy()
            .into_owned(),
    };
    let long = wide(&cwd);
    if long.len() <= 260 {
        return Ok(cwd);
    }
    let mut short = vec![0_u16; long.len()];
    // SAFETY: the buffer holds as many units as it is said to.
    let length = unsafe { GetShortPathNameW(long.as_ptr(), short.as_mut_ptr(), short.len() as u32) }
        as usize;
    match short.get(..length) {
        Some(short) if length > 0 => Ok(String::from_utf16_lossy(short)),
        _ => Err(last_error()),
    }
}

/// The command, and the parent's ends of its pipes.
struct Started {
    process: OwnedHandle,
    pid: u32,
    stdin: Option<NamedPipeClient>,
    outputs: [Option<NamedPipeClient>; 2],
}

fn start(spec: &SpawnSpec) -> Result<Started, &'static str> {
    // `IsWindowsBatchFile`: a script is not started without a shell.
    let trimmed = spec
        .file
        .trim_end_matches(['.', ' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    if let Some((_, extension)) = trimmed.rsplit_once('.')
        && (extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat"))
    {
        return Err("EINVAL");
    }

    let env = match &spec.env {
        Some(env) => env.clone(),
        None => super::system::process_env(),
    };
    let env = program_env(&env, |name| std::env::var(name).ok());
    let mut block: Vec<u16> = Vec::new();
    for (key, value) in &env {
        block.extend(wide(&format!("{key}={value}")));
    }
    if env.is_empty() {
        block.push(0);
    }
    block.push(0);
    let cwd = working_directory(spec)?;
    let own_path = std::env::var("PATH").ok();
    let path = path_of(&env).or(own_path.as_deref());

    let mut parents: [Option<NamedPipeClient>; 3] = [None, None, None];
    let mut children = Vec::with_capacity(3);
    for (at, parent) in parents.iter_mut().enumerate() {
        let piped = match spec.stdio {
            Stdio::Ignore => false,
            Stdio::Output => at != 0,
            Stdio::All => true,
        };
        if piped {
            let (ours, theirs) = pipe(at == 0)?;
            *parent = Some(ours);
            children.push(theirs);
        } else {
            children.push(nul(at == 0)?);
        }
    }

    // SAFETY: the name is an empty null-terminated string.
    let look_in_cwd = unsafe { NeedCurrentDirectoryForExePathW(wide("").as_ptr()) } != 0;
    let program = search_path(&spec.file, &cwd, path, look_in_cwd, &is_file)
        .ok_or(sb_log::node_fs::code_of_win32(ERROR_FILE_NOT_FOUND as i32))?;

    let mut line = wide(&if spec.verbatim {
        [std::slice::from_ref(&spec.file), &spec.args]
            .concat()
            .join(" ")
    } else {
        command_line(&spec.file, &spec.args)
    });
    let handle = |at: usize| {
        children
            .get(at)
            .map_or(INVALID_HANDLE_VALUE, |h| h.as_raw_handle() as HANDLE)
    };
    // SAFETY: a structure of numbers and pointers, for which zero is empty.
    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = size_of::<STARTUPINFOW>() as u32;
    startup.dwFlags = STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW;
    startup.hStdInput = handle(0);
    startup.hStdOutput = handle(1);
    startup.hStdError = handle(2);
    let mut flags = CREATE_UNICODE_ENVIRONMENT;
    if spec.windows_hide {
        flags |= CREATE_NO_WINDOW;
        startup.wShowWindow = SW_HIDE as u16;
    } else {
        startup.wShowWindow = SW_SHOWDEFAULT as u16;
    }
    if spec.detached {
        flags |= DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED;
    }
    // SAFETY: filled by the call.
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the strings and the block are terminated and live across the call, as do the
    // handles the child inherits.
    let made = unsafe {
        CreateProcessW(
            wide(&program).as_ptr(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            TRUE,
            flags,
            block.as_ptr().cast(),
            wide(&cwd).as_ptr(),
            &raw const startup,
            &raw mut info,
        )
    };
    if made == 0 {
        return Err(last_error());
    }
    let process = owned(info.hProcess)?;
    let thread = owned(info.hThread)?;
    if !spec.detached {
        assign_to_job(info.hProcess);
    } else {
        // SAFETY: the new process's first thread.
        if unsafe { ResumeThread(thread.as_raw_handle() as HANDLE) } == u32::MAX {
            let code = last_error();
            // SAFETY: the new process.
            unsafe { TerminateProcess(info.hProcess, 1) };
            return Err(code);
        }
    }
    let [stdin, stdout, stderr] = parents;
    Ok(Started {
        process,
        pid: info.dwProcessId,
        stdin,
        outputs: [stdout, stderr],
    })
}

/// `uv__kill`, on the handle of a child.
fn terminate(process: HANDLE, signal: i32) -> Result<(), &'static str> {
    let gone = || {
        let mut status = 0;
        // SAFETY: the handle is open and the number is written to a local.
        let read = unsafe { GetExitCodeProcess(process, &raw mut status) } != 0;
        // SAFETY: the handle is open.
        (read && status != STILL_ACTIVE as u32)
            || unsafe { WaitForSingleObject(process, 0) } == WAIT_OBJECT_0
    };
    match signal {
        2 | 3 | 9 | 15 => {
            // SAFETY: the handle is open.
            if unsafe { TerminateProcess(process, 1) } != 0 {
                return Ok(());
            }
            // SAFETY: reads this thread's last error.
            let error = unsafe { GetLastError() };
            if error == ERROR_ACCESS_DENIED && gone() {
                return Err("ESRCH");
            }
            Err(sb_log::node_fs::code_of_win32(error as i32))
        }
        0 if gone() => Err("ESRCH"),
        0 => Ok(()),
        _ => Err("ENOSYS"),
    }
}

/// An output, while it is open.
type Output = RefCell<Option<NamedPipeClient>>;

/// Reads of one pipe before the rest of the loop has its turn.
const READS: usize = 32;

/// What a stream nobody reads takes in advance (`highWaterMark`).
const AHEAD: usize = 64 * 1024;

/// What the thread that waits for the process tells the spine.
#[derive(Default)]
struct Ended {
    code: Option<u32>,
    waker: Option<Waker>,
}

struct SystemChild {
    pid: Option<i32>,
    listener: Listener,
    /// Taken when the exit is heard.
    process: RefCell<Option<Arc<OwnedHandle>>>,
    ended: Arc<Mutex<Ended>>,
    stdin: RefCell<Option<NamedPipeClient>>,
    outputs: [Output; 2],
    /// Set for an output nobody takes: how much of it was read all the same.
    ahead: Cell<[Option<usize>; 2]>,
    /// The signal `child.kill` ended it with (`uv_process_t.exit_signal`).
    exit_signal: Cell<i32>,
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
        let name = signal.to_ascii_uppercase();
        let (Some(process), Some(mut number)) =
            (self.process.borrow().clone(), signal_number(&name))
        else {
            return false;
        };
        // Node sends `SIGKILL` for what libuv cannot send here.
        if ![9, 15, 2, 3, 28].contains(&number) {
            number = 9;
        }
        match terminate(process.as_raw_handle() as HANDLE, number) {
            Ok(()) => {
                self.exit_signal.set(number);
                true
            }
            Err("ESRCH") => false,
            Err(code) => {
                (self.listener)(ChildEvent::Error(ProcError::System {
                    message: format!("kill {code}"),
                    code: code.to_owned(),
                }));
                false
            }
        }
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
    /// Hears what has come: the pipes, then the exit. Ready once both are over, with false when
    /// a pipe may hold more.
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
        if self.process.borrow().is_none() {
            return Poll::Pending;
        }
        let code = {
            let mut ended = self.ended.lock().unwrap_or_else(PoisonError::into_inner);
            ended.waker = Some(cx.waker().clone());
            ended.code
        };
        let Some(code) = code else {
            return Poll::Pending;
        };
        drop(self.process.take());
        // Node destroys the child's stdin when it exits.
        drop(self.stdin.take());
        Poll::Ready(match signal_name(self.exit_signal.get()) {
            Some(name) => ExitStatus {
                code: None,
                signal: Some(name),
            },
            None => ExitStatus {
                code: Some(i64::from(code)),
                signal: None,
            },
        })
    }
}

/// The next chunk of an open pipe. An empty one is its end, which closes it.
fn read(output: &Output, cx: &mut Context<'_>, buffer: &mut [u8]) -> Poll<Vec<u8>> {
    let mut output = output.borrow_mut();
    let Some(stream) = &mut *output else {
        return Poll::Pending;
    };
    let mut chunk = ReadBuf::new(buffer);
    // A failed read ends the stream as well: a broken pipe is its end here.
    if Pin::new(stream).poll_read(cx, &mut chunk).is_pending() {
        return Poll::Pending;
    }
    if chunk.filled().is_empty() {
        drop(output.take());
    }
    Poll::Ready(chunk.filled().to_vec())
}

/// Waits for the process on a thread of its own, as libuv waits on one of the system's.
fn wait_for(process: Arc<OwnedHandle>, ended: Arc<Mutex<Ended>>) -> io::Result<()> {
    std::thread::Builder::new()
        .name("child-wait".to_owned())
        .stack_size(64 * 1024)
        .spawn(move || {
            let handle = process.as_raw_handle() as HANDLE;
            let mut code = 0;
            // SAFETY: the handle stays open while this thread holds it.
            unsafe {
                WaitForSingleObject(handle, INFINITE);
                GetExitCodeProcess(handle, &raw mut code);
            }
            let waker = {
                let mut ended = ended.lock().unwrap_or_else(PoisonError::into_inner);
                ended.code = Some(code);
                ended.waker.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        })
        .map(drop)
}

pub(super) fn spawn(spec: SpawnSpec, listener: Listener) -> Result<Rc<dyn Child>, ProcError> {
    let started = match start(&spec) {
        Ok(started) => started,
        Err(code) => return failed(&spec, code, listener),
    };
    let process = Arc::new(started.process);
    let ended = Arc::<Mutex<Ended>>::default();
    if let Err(error) = wait_for(process.clone(), ended.clone()) {
        return failed(&spec, sb_log::node_fs::code(&error), listener);
    }
    let [stdout, stderr] = started.outputs;
    let child = Rc::new(SystemChild {
        pid: i32::try_from(started.pid).ok(),
        listener: listener.clone(),
        process: RefCell::new(Some(process)),
        ended,
        stdin: RefCell::new(started.stdin),
        outputs: [RefCell::new(stdout), RefCell::new(stderr)],
        ahead: Cell::default(),
        exit_signal: Cell::default(),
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

/// What Node does with a failed `uv_spawn`: a few errors are reported on the child, the rest
/// are thrown.
fn failed(
    spec: &SpawnSpec,
    code: &'static str,
    listener: Listener,
) -> Result<Rc<dyn Child>, ProcError> {
    if !["EACCES", "EAGAIN", "EMFILE", "ENFILE", "ENOENT"].contains(&code) {
        return Err(ProcError::System {
            message: format!("spawn {code}"),
            code: code.to_owned(),
        });
    }
    let message = format!("spawn {} {code}", spec.file);
    let child = SystemChild {
        pid: None,
        listener: listener.clone(),
        process: RefCell::default(),
        ended: Arc::default(),
        stdin: RefCell::default(),
        outputs: Default::default(),
        ahead: Cell::default(),
        exit_signal: Cell::default(),
        exit: RefCell::default(),
        has_output: spec.stdio != Stdio::Ignore && !["EMFILE", "ENFILE"].contains(&code),
        waiting: Cell::default(),
    };
    sb_rt::detach("child", async move {
        sb_rt::next_tick().await;
        listener(ChildEvent::Error(ProcError::System {
            message,
            code: code.to_owned(),
        }));
        listener(ChildEvent::Close(ExitStatus {
            code: Some(uv_number(code)),
            signal: None,
        }));
        Ok(())
    });
    Ok(Rc::new(child))
}

/// `process.kill(pid, signal)`.
pub(super) fn kill(pid: f64, signal: &str) -> bool {
    let signal = if signal.is_empty() { "SIGTERM" } else { signal };
    match signal_number(signal) {
        Some(number) if pid == f64::from(pid as i32) => {
            sb_log::node_process::kill(pid as i32, number).is_ok()
        }
        _ => false,
    }
}
