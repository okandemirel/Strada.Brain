//! The terminal's modes, as `readline` sets them through libuv.

#![allow(unsafe_code)] // The terminal's modes have no safe form in the standard library.

use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::{Mutex, OnceLock, PoisonError};

/// The settings the terminal had before it was first made raw, which the process leaves behind.
static FIRST: OnceLock<libc::termios> = OnceLock::new();

/// The settings it had before it was last made raw; `None` while it is not.
static BEFORE: Mutex<Option<libc::termios>> = Mutex::new(None);

fn settings() -> Option<libc::termios> {
    // SAFETY: an all zero `termios` is a valid value, which tcgetattr then overwrites.
    let mut now: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: `now` is writable; a descriptor that is no terminal answers an error.
    (unsafe { libc::tcgetattr(0, &raw mut now) } == 0).then_some(now)
}

fn set(to: &libc::termios) {
    // SAFETY: `to` is a `termios` that tcgetattr filled.
    unsafe {
        libc::tcsetattr(0, libc::TCSADRAIN, to);
    }
}

/// `setRawMode(true)`: `uv_tty_set_mode(UV_TTY_MODE_RAW)`, when standard input is a terminal.
pub(super) fn raw() {
    let mut before = BEFORE.lock().unwrap_or_else(PoisonError::into_inner);
    if before.is_some() {
        return;
    }
    let Some(now) = settings() else {
        return;
    };
    FIRST.get_or_init(|| {
        restore_at_the_end();
        now
    });
    *before = Some(now);
    let mut raw = now;
    raw.c_iflag &= !(libc::BRKINT | libc::ICRNL | libc::INPCK | libc::ISTRIP | libc::IXON);
    raw.c_oflag |= libc::ONLCR;
    raw.c_cflag |= libc::CS8;
    raw.c_lflag &= !(libc::ECHO | libc::ICANON | libc::IEXTEN | libc::ISIG);
    raw.c_cc[libc::VMIN] = 1;
    raw.c_cc[libc::VTIME] = 0;
    set(&raw);
}

/// `ResetStdio`: also from the background, where changing a terminal would stop the process.
extern "C" fn cooked_at_exit() {
    let Some(first) = FIRST.get() else {
        return;
    };
    // SAFETY: async-signal-safe calls on values of this frame; `first` was filled by tcgetattr.
    unsafe {
        let mut stop: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&raw mut stop);
        libc::sigaddset(&raw mut stop, libc::SIGTTOU);
        libc::pthread_sigmask(libc::SIG_BLOCK, &raw const stop, std::ptr::null_mut());
        libc::tcsetattr(0, libc::TCSANOW, first);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &raw const stop, std::ptr::null_mut());
    }
}

/// A signal nobody handles ends the process: the terminal goes back first, as Node does it.
extern "C" fn cooked_and_ended(signal: libc::c_int) {
    // SAFETY: sigaction, tcsetattr, signal and raise are async-signal-safe.
    unsafe {
        let mut installed: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &raw mut installed);
        // Someone who took the signal over calls this first: the process is theirs to end.
        if installed.sa_sigaction == handler() {
            cooked_at_exit();
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
    }
}

fn handler() -> libc::sighandler_t {
    cooked_and_ended as extern "C" fn(libc::c_int) as libc::sighandler_t
}

fn restore_at_the_end() {
    // SAFETY: registers functions that only restore the terminal; a signal that already has a
    // handler keeps it.
    unsafe {
        libc::atexit(cooked_at_exit);
        for signal in [libc::SIGINT, libc::SIGTERM] {
            let mut installed: libc::sigaction = std::mem::zeroed();
            libc::sigaction(signal, std::ptr::null(), &raw mut installed);
            if installed.sa_sigaction == libc::SIG_DFL {
                libc::signal(signal, handler());
            }
        }
    }
}

/// `setRawMode(false)`.
pub(super) fn cooked() {
    let mut before = BEFORE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(before) = before.take() {
        set(&before);
    }
}

/// `process.kill(process.pid, "SIGTSTP")`.
pub(super) fn stop() {
    // SAFETY: sends this process the signal that stops it.
    unsafe {
        libc::kill(libc::getpid(), libc::SIGTSTP);
    }
}

/// The columns and the rows of standard output, 0 when the terminal tells none.
pub(super) fn size() -> (usize, usize) {
    // SAFETY: an all zero `winsize` is a valid value, which the call overwrites.
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    // SAFETY: `size` is what the request writes.
    unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &raw mut size) };
    (usize::from(size.ws_col), usize::from(size.ws_row))
}

/// Waits until standard input has something to read, or has ended: `false` when `stop` has
/// first. `select`, since `poll` does not know every terminal on macOS.
pub(super) fn readable(stop: &UnixStream) -> bool {
    let stop = stop.as_raw_fd();
    if usize::try_from(stop).is_ok_and(|fd| fd >= libc::FD_SETSIZE) {
        return true;
    }
    loop {
        // SAFETY: `wanted` is a set of this frame, and both descriptors are below its size.
        let (ready, stopped) = unsafe {
            let mut wanted: libc::fd_set = std::mem::zeroed();
            libc::FD_SET(0, &raw mut wanted);
            libc::FD_SET(stop, &raw mut wanted);
            let none = std::ptr::null_mut();
            let ready = libc::select(stop + 1, &raw mut wanted, none, none, std::ptr::null_mut());
            (ready, libc::FD_ISSET(stop, &raw const wanted))
        };
        if ready >= 0 {
            return !stopped;
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return true;
        }
    }
}
