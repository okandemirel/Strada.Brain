//! The process's terminal behind a [`line_editor`](super::line_editor): raw mode while the
//! interface is open, the keys of standard input, the window's width and `process.stdout`.

use std::cell::RefCell;
use std::io::{IsTerminal, PipeWriter};
use std::rc::Rc;
use std::sync::Once;
use std::sync::atomic::{AtomicPtr, Ordering};

use sb_channels::channels::cli::repl::{Readline, ReadlineEvents, Terminal};
use sb_channels::channels::cli::stdio::{StdTerminal, Utf8Chunks, read_stdin};
use sb_rt::{date_now, set_immediate, start};
use tokio::signal::unix::{SignalKind, signal};

use super::line_editor::{Editor, Screen};

/// The terminal's modes from before raw mode; null while it is not in raw mode.
static SAVED: AtomicPtr<libc::termios> = AtomicPtr::new(std::ptr::null_mut());

/// What ends a process in raw mode without its say, besides leaving it.
const ENDING: [libc::c_int; 2] = [libc::SIGINT, libc::SIGTERM];

/// Gives the terminal its modes back. Safe in a signal handler.
#[allow(unsafe_code)]
fn restore() {
    let saved = SAVED.load(Ordering::SeqCst);
    // SAFETY: a pointer that is not null is to modes that are never freed.
    if let Some(saved) = unsafe { saved.as_ref() } {
        // SAFETY: reads the modes it is given.
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSADRAIN, saved) };
    }
}

extern "C" fn restore_at_exit() {
    restore();
}

/// Node gives the terminal back before a signal ends it.
#[allow(unsafe_code)]
extern "C" fn restore_and_raise(number: libc::c_int) {
    restore();
    // SAFETY: both are safe in a signal handler.
    unsafe {
        libc::signal(number, libc::SIG_DFL);
        libc::raise(number);
    }
}

/// Sets what `number` does, where it did `from`.
#[allow(unsafe_code)]
fn swap_handler(number: libc::c_int, from: libc::sighandler_t, to: libc::sighandler_t) {
    // SAFETY: `now` and `new` are whole `sigaction`s, zeroed being an empty mask and no flags.
    unsafe {
        let mut now: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(number, std::ptr::null(), &raw mut now) == 0 && now.sa_sigaction == from
        {
            let mut new: libc::sigaction = std::mem::zeroed();
            new.sa_sigaction = to;
            libc::sigaction(number, &raw const new, std::ptr::null_mut());
        }
    }
}

/// `setRawMode`, as libuv does it; output keeps its processing.
#[allow(unsafe_code)]
fn set_raw_mode(raw: bool) {
    let handler = restore_and_raise as extern "C" fn(libc::c_int) as libc::sighandler_t;
    if !raw {
        restore();
        SAVED.store(std::ptr::null_mut(), Ordering::SeqCst);
        for number in ENDING {
            swap_handler(number, handler, libc::SIG_DFL);
        }
        return;
    }
    if !std::io::stdin().is_terminal() {
        return;
    }
    // SAFETY: zeroed modes are only written to.
    let mut modes: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: writes the terminal's modes into `modes`.
    if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &raw mut modes) } != 0 {
        return;
    }
    static AT_EXIT: Once = Once::new();
    AT_EXIT.call_once(|| {
        // SAFETY: the function takes and returns nothing.
        unsafe { libc::atexit(restore_at_exit) };
    });
    SAVED.store(Box::into_raw(Box::new(modes)), Ordering::SeqCst);
    for number in ENDING {
        swap_handler(number, libc::SIG_DFL, handler);
    }
    modes.c_iflag &= !(libc::BRKINT | libc::ICRNL | libc::INPCK | libc::ISTRIP | libc::IXON);
    modes.c_cflag |= libc::CS8;
    modes.c_lflag &= !(libc::ECHO | libc::ICANON | libc::IEXTEN | libc::ISIG);
    modes.c_cc[libc::VMIN] = 1;
    modes.c_cc[libc::VTIME] = 0;
    // SAFETY: reads the modes it is given.
    unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSADRAIN, &raw const modes) };
}

struct Tty {
    editor: RefCell<Editor>,
    events: ReadlineEvents,
    /// Dropped to end the thread that reads standard input.
    reading: RefCell<Option<PipeWriter>>,
}

impl Tty {
    /// `rl.close()` of the terminal's side.
    fn release(&self) {
        set_raw_mode(false);
        self.reading.borrow_mut().take();
        (self.events.close)();
    }

    /// Runs `act` on the editor with this terminal as its screen.
    fn edit(&self, act: impl FnOnce(&mut Editor, &mut dyn Screen)) {
        act(&mut self.editor.borrow_mut(), &mut Process(self));
    }
}

/// The screen of the editor.
struct Process<'a>(&'a Tty);

impl Screen for Process<'_> {
    fn write(&mut self, text: &str) {
        StdTerminal.write(text);
    }

    fn columns(&self) -> Option<usize> {
        // SAFETY: zeroed, then only written by the call.
        #[allow(unsafe_code)]
        let (failed, size) = unsafe {
            let mut size: libc::winsize = std::mem::zeroed();
            let failed = libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &raw mut size);
            (failed, size)
        };
        (failed == 0 && size.ws_col > 0).then(|| usize::from(size.ws_col))
    }

    fn line(&mut self, line: String, answers: bool) {
        // Nothing listens for `'line'`.
        if answers {
            (self.0.events.line)(line);
        }
    }

    fn close(&mut self) {
        self.0.release();
    }

    fn suspend(&mut self) {
        set_raw_mode(false);
        // SAFETY: sends a signal to this process; it goes on from here when continued.
        #[allow(unsafe_code)]
        unsafe {
            libc::kill(libc::getpid(), libc::SIGTSTP);
        }
        set_raw_mode(true);
    }
}

struct Handle(Rc<Tty>);

impl Readline for Handle {
    fn close(&self) {
        if self.0.editor.borrow().closed() {
            return;
        }
        self.0.editor.borrow_mut().shut();
        self.0.release();
    }

    // The wizard and the launcher ask by `question` only.
    fn prompt(&self) {}

    fn set_prompt(&self, _prompt: &str) {}

    fn question(&self, prompt: &str) -> bool {
        self.0.edit(|editor, screen| {
            if !editor.closed() {
                editor.question(prompt, screen);
            }
        });
        true
    }
}

/// `readline.createInterface` on a terminal.
pub(super) fn open(events: ReadlineEvents, dumb: bool) -> Rc<dyn Readline> {
    let (stop, reading) = match std::io::pipe() {
        Ok((stop, reading)) => (Some(stop), Some(reading)),
        Err(_) => (None, None),
    };
    let tty = Rc::new(Tty {
        editor: RefCell::new(Editor::new(dumb)),
        events,
        reading: RefCell::new(reading),
    });
    set_raw_mode(true);
    follow_size(tty.clone());
    let keys = tty.clone();
    drop(start(async move {
        // Nothing is emitted while the code that opened the interface still runs.
        set_immediate().await;
        let mut input = match stop {
            Some(stop) if !keys.editor.borrow().closed() => read_stdin(stop),
            _ => return,
        };
        let mut decoder = Utf8Chunks::default();
        loop {
            let chunk = input.recv().await.unwrap_or_default();
            if keys.editor.borrow().closed() {
                return;
            }
            if chunk.is_empty() {
                keys.edit(|editor, screen| editor.end(screen));
                return;
            }
            let text = decoder.take(&chunk);
            keys.edit(|editor, screen| editor.feed(&text, date_now(), screen));
            set_immediate().await;
        }
    }));
    Rc::new(Handle(tty))
}

/// `output.on('resize')`.
fn follow_size(tty: Rc<Tty>) {
    let Ok(mut changes) = signal(SignalKind::window_change()) else {
        return;
    };
    drop(start(async move {
        while changes.recv().await.is_some() {
            tty.edit(|editor, screen| editor.resize(screen));
        }
    }));
}
