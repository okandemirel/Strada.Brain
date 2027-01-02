//! The terminal's modes, as `readline` sets them through libuv.

#![allow(unsafe_code)] // The terminal's modes have no safe form in the standard library.

use std::io::IsTerminal;
use std::sync::OnceLock;

/// The settings the terminal had before it was first made raw.
static BEFORE: OnceLock<libc::termios> = OnceLock::new();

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

/// `uv_tty_set_mode(UV_TTY_MODE_RAW)` on standard input, when it is a terminal.
fn make_raw() {
    let Some(mut raw) = settings() else {
        return;
    };
    let before = *BEFORE.get_or_init(|| {
        restore_at_the_end();
        raw
    });
    raw = before;
    raw.c_iflag &= !(libc::BRKINT | libc::ICRNL | libc::INPCK | libc::ISTRIP | libc::IXON);
    raw.c_cflag |= libc::CS8;
    raw.c_lflag &= !(libc::ECHO | libc::ICANON | libc::IEXTEN | libc::ISIG);
    raw.c_cc[libc::VMIN] = 1;
    raw.c_cc[libc::VTIME] = 0;
    set(&raw);
}

/// Whether the interface is to edit the line: its output is a terminal. Its input is then put
/// into raw mode.
pub(super) fn raw() -> bool {
    let terminal = std::io::stdout().is_terminal();
    if terminal && std::io::stdin().is_terminal() {
        make_raw();
    }
    terminal
}

extern "C" fn cooked_at_exit() {
    cooked();
}

/// A signal nobody handles ends the process: the terminal goes back first, as Node does it.
extern "C" fn cooked_and_ended(signal: libc::c_int) {
    // SAFETY: sigaction, tcsetattr, signal and raise are async-signal-safe.
    unsafe {
        let mut installed: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &raw mut installed);
        // Someone who took the signal over calls this first: the process is theirs to end.
        if installed.sa_sigaction == handler() {
            cooked();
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
    if let Some(before) = BEFORE.get() {
        set(before);
    }
}

/// Ctrl+Z: stops the process, and takes the terminal again once it is continued.
pub(super) fn suspend() {
    cooked();
    // SAFETY: sends this process the signal that stops it.
    unsafe {
        libc::raise(libc::SIGTSTP);
    }
    make_raw();
}

/// `process.stdout.columns`, 0 when the terminal tells none.
pub(super) fn columns() -> usize {
    // SAFETY: an all zero `winsize` is a valid value, which the call overwrites.
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    // SAFETY: `size` is what the request writes.
    let told = unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &raw mut size) };
    if told == 0 {
        usize::from(size.ws_col)
    } else {
        0
    }
}
