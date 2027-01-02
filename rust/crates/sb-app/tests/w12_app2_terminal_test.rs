//! The wizard's terminal on a real pseudo-terminal (unit W12-APP2, F220.3): raw mode and its
//! end, the keys, and what is typed while a program the wizard started has the terminal.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods, unsafe_code)]

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sb_app::core::terminal_wizard::{Commands, SystemCommands, SystemTerminal};
use sb_channels::channels::cli::repl::{ReadlineEvents, Terminal};
use sb_rt::Task;

const CHILD: &str = "SB_W12_APP2_TERMINAL";
const LIMIT: Duration = Duration::from_secs(60);

/// Whether the terminal on `fd` still gathers lines itself.
fn gathers_lines(fd: i32) -> bool {
    // SAFETY: zeroed modes are only written to.
    let mut modes: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: writes the terminal's modes into `modes`.
    assert_eq!(unsafe { libc::tcgetattr(fd, &raw mut modes) }, 0);
    modes.c_lflag & libc::ICANON != 0
}

/// What the child does: asks, and says what it was told.
async fn ask_and_tell() {
    let env = [("PATH".to_owned(), std::env::var("PATH").unwrap())].into();
    let terminal = Rc::new(SystemTerminal::new(&env));
    let answer: Rc<std::cell::RefCell<Option<Task<String>>>> = Rc::default();
    let (pending, console) = (answer.clone(), terminal.clone());
    let rl = terminal.create_interface(ReadlineEvents {
        line: Box::new(move |line| {
            if let Some(question) = pending.borrow_mut().take() {
                question.settle(line);
            }
        }),
        close: Box::new(move || {
            console.log(&format!("<closed lines={}>", gathers_lines(0)));
            std::process::exit(0);
        }),
    });
    let ask = async |prompt: &str| {
        let task = Task::pending();
        *answer.borrow_mut() = Some(task.clone());
        assert!(rl.question(prompt));
        task.await
    };
    let first = ask("first? ").await;
    terminal.log(&format!("<1 {first}>"));
    // It reads late, so that what is typed lies there for whoever else reads.
    let program = "echo '<program>'; sleep 1; read typed; echo \"<read $typed>\"";
    let code = SystemCommands.run_inherited("sh", &["-c", program], "/", &env, false);
    terminal.log(&format!("<ran {code:?}>"));
    let second = ask("second? ").await;
    terminal.log(&format!("<2 {second}>"));
    let third = ask("third? ").await;
    terminal.log(&format!("<3 {third}>"));
}

#[test]
fn child() {
    if std::env::var(CHILD).is_ok() {
        sb_rt::run(async {
            ask_and_tell().await;
            Ok::<(), String>(())
        })
        .unwrap()
        .unwrap();
    }
}

struct Pty {
    master: File,
    /// Held so that the modes can be looked at when the child is gone.
    slave: OwnedFd,
    output: mpsc::Receiver<Vec<u8>>,
    seen: String,
    child: Child,
}

impl Pty {
    fn start() -> Self {
        let size = libc::winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let (mut master, mut slave) = (0, 0);
        // SAFETY: both descriptors are written on success; the name and modes are not asked for.
        let failed = unsafe {
            libc::openpty(
                &raw mut master,
                &raw mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::from_ref(&size).cast_mut(),
            )
        };
        assert_eq!(failed, 0);
        // SAFETY: two descriptors that were just opened and are owned by nothing else.
        let (master, slave) = unsafe { (File::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "child", "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .env("TERM", "xterm")
            // A group of its own, so that what it started can be ended with it.
            .process_group(0)
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .spawn()
            .unwrap();
        let (send, output) = mpsc::channel();
        let mut reader = master.try_clone().unwrap();
        std::thread::spawn(move || {
            let mut chunk = [0_u8; 4096];
            while let Ok(read @ 1..) = reader.read(&mut chunk) {
                if send.send(chunk[..read].to_vec()).is_err() {
                    break;
                }
            }
        });
        Self {
            master,
            slave,
            output,
            seen: String::new(),
            child,
        }
    }

    /// Reads until `wanted` was written, and drops what was written up to it.
    fn wait_for(&mut self, wanted: &str) -> String {
        let end = Instant::now() + LIMIT;
        loop {
            if let Some(at) = self.seen.find(wanted) {
                let rest = self.seen.split_off(at + wanted.len());
                return std::mem::replace(&mut self.seen, rest);
            }
            let left = end.saturating_duration_since(Instant::now());
            match self.output.recv_timeout(left) {
                Ok(chunk) => self.seen.push_str(&String::from_utf8_lossy(&chunk)),
                Err(error) => panic!("no {wanted:?} ({error}) in {:?}", self.seen),
            }
        }
    }

    fn type_keys(&mut self, keys: &str) {
        self.master.write_all(keys.as_bytes()).unwrap();
    }

    fn finish(&mut self) {
        let end = Instant::now() + LIMIT;
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < end, "the child did not end");
            let _ = self.output.recv_timeout(Duration::from_millis(20));
        }
    }
}

impl Drop for Pty {
    /// A failed test leaves nothing running, which would hold its output open.
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let group = libc::pid_t::try_from(self.child.id()).unwrap();
            // SAFETY: a signal to the group of a child not yet waited for.
            unsafe { libc::kill(-group, libc::SIGKILL) };
        }
    }
}

#[test]
fn a_terminal_is_edited_left_to_a_program_and_given_back() {
    let mut pty = Pty::start();
    pty.wait_for("first? \x1b[8G");
    assert!(!gathers_lines(pty.slave.as_raw_fd()));
    // Left, a character before it, Home, Ctrl+D on a line that has text.
    pty.type_keys("ac\x1b[Db\x1b[H\x04\r");
    pty.wait_for("<1 bc>");
    pty.wait_for("<program>");
    // Typed while the program runs: the program's, not the next answer's.
    pty.type_keys("for the program\n");
    pty.wait_for("<read for the program>");
    pty.wait_for("<ran Some(0)>");
    pty.wait_for("second? \x1b[9G");
    // Up brings back the first answer.
    pty.type_keys("\x1b[A!\r");
    pty.wait_for("<2 bc!>");
    pty.wait_for("third? \x1b[8G");
    // Ctrl+D on an empty line closes, with the terminal as it was.
    pty.type_keys("\x04");
    pty.wait_for("<closed lines=true>");
    pty.finish();
}

#[test]
fn a_signal_that_ends_the_process_gives_the_terminal_back() {
    let mut pty = Pty::start();
    pty.wait_for("first? \x1b[8G");
    assert!(!gathers_lines(pty.slave.as_raw_fd()));
    let pid = libc::pid_t::try_from(pty.child.id()).unwrap();
    // SAFETY: a signal to the child that was just started and not yet waited for.
    assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
    let end = Instant::now() + LIMIT;
    while pty.child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < end, "the child did not end");
        let _ = pty.output.recv_timeout(Duration::from_millis(20));
    }
    assert!(gathers_lines(pty.slave.as_raw_fd()));
}
