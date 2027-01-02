//! The wizard's terminal where it is stopped, resized or only half a terminal (unit W12-APP2,
//! F220.3). What is expected is what Node 26.15.0 and the original did on the same terminal.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods, unsafe_code)]

mod common;

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sb_app::core::terminal_wizard::SystemTerminal;
use sb_channels::channels::cli::repl::{ReadlineEvents, Terminal};
use sb_rt::Task;

const CHILD: &str = "SB_W12_APP2C_TERMINAL";
const LIMIT: Duration = Duration::from_secs(60);

#[test]
fn child() {
    if std::env::var(CHILD).is_err() {
        return;
    }
    sb_rt::run(async {
        let answer: Task<String> = Task::pending();
        let pending = answer.clone();
        let terminal = Rc::new(SystemTerminal::new(&Default::default()));
        let console = terminal.clone();
        let rl = terminal.create_interface(ReadlineEvents {
            line: Box::new(move |line| {
                pending.settle(line);
            }),
            close: Box::new(move || console.log("<closed>")),
        });
        assert!(rl.question("first? "));
        terminal.log(&format!("<1 {}>", answer.await));
        Ok::<(), String>(())
    })
    .unwrap()
    .unwrap();
}

fn modes(terminal: &File) -> libc::termios {
    // SAFETY: zeroed modes are only written to.
    let mut modes: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: writes the terminal's modes into `modes`.
    let failed = unsafe { libc::tcgetattr(terminal.as_raw_fd(), &raw mut modes) };
    assert_eq!(failed, 0);
    modes
}

fn gathers_lines(terminal: &File) -> bool {
    modes(terminal).c_lflag & libc::ICANON != 0
}

struct Asking {
    master: File,
    slave: File,
    output: mpsc::Receiver<Vec<u8>>,
    seen: String,
    child: Child,
}

impl Asking {
    fn start(prepare: impl FnOnce(&File)) -> Self {
        let _spawning = common::spawning();
        let pty = common::pty(80);
        prepare(&pty.slave);
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "child", "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            // A group of its own, so that the signals of this test are only its.
            .process_group(0)
            .stdin(Stdio::from(pty.slave.try_clone().unwrap()))
            .stdout(Stdio::from(pty.slave.try_clone().unwrap()))
            .spawn()
            .unwrap();
        let (send, output) = mpsc::channel();
        let mut reader = pty.master.try_clone().unwrap();
        std::thread::spawn(move || {
            let mut chunk = [0_u8; 4096];
            while let Ok(read @ 1..) = reader.read(&mut chunk) {
                if send.send(chunk[..read].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut asking = Self {
            master: pty.master,
            slave: pty.slave,
            output,
            seen: String::new(),
            child,
        };
        asking.wait_for("first? \x1b[8G");
        asking
    }

    /// Reads until `wanted` was written, and answers what was written before it.
    fn wait_for(&mut self, wanted: &str) -> String {
        let end = Instant::now() + LIMIT;
        loop {
            if let Some((before, rest)) = self.seen.split_once(wanted) {
                let (before, rest) = (before.to_owned(), rest.to_owned());
                self.seen = rest;
                return before;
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

    fn signal(&self, number: libc::c_int) {
        let pid = libc::pid_t::try_from(self.child.id()).unwrap();
        // SAFETY: a signal to the child, which is not yet waited for.
        assert_eq!(unsafe { libc::kill(pid, number) }, 0);
    }

    /// Waits until the child stops or ends.
    fn changed(&mut self) -> ExitStatus {
        let pid = libc::pid_t::try_from(self.child.id()).unwrap();
        // A minute of looks, however busy the machine is.
        for _ in 0..6000 {
            let mut status = 0;
            let flags = libc::WUNTRACED | libc::WNOHANG;
            // SAFETY: writes the status of the child of this test.
            if unsafe { libc::waitpid(pid, &raw mut status, flags) } == pid {
                return ExitStatus::from_raw(status);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the child neither stopped nor ended");
    }

    fn resize(&self, columns: u16) {
        let size = libc::winsize {
            ws_row: 24,
            ws_col: columns,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: reads the size it is given.
        let failed =
            unsafe { libc::ioctl(self.slave.as_raw_fd(), libc::TIOCSWINSZ, &raw const size) };
        assert_eq!(failed, 0);
        // The terminal is not the child's controlling one, so the kernel tells it nothing.
        self.signal(libc::SIGWINCH);
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn ctrl_z_gives_the_terminal_back_and_a_question_ends_the_process_when_it_goes_on() {
    let mut asking = Asking::start(|_| {});
    assert!(!gathers_lines(&asking.slave));
    // What follows in the same chunk is still typed.
    asking.type_keys("ab\x1acd");
    assert_eq!(asking.changed().stopped_signal(), Some(libc::SIGTSTP));
    assert!(gathers_lines(&asking.slave));
    asking.signal(libc::SIGCONT);
    assert_eq!(asking.wait_for("\x1b[1G\x1b[0Jfirst? abcd\x1b[12G"), "abcd");
    assert_eq!(asking.changed().code(), Some(0));
    assert!(gathers_lines(&asking.slave));
    assert_eq!(asking.seen, "");
}

#[test]
fn the_line_is_only_drawn_again_for_another_size() {
    let mut asking = Asking::start(|_| {});
    asking.type_keys("ab");
    asking.wait_for("ab");
    asking.resize(80);
    // Long enough for the signal to be met on its own.
    std::thread::sleep(Duration::from_millis(300));
    asking.type_keys("c");
    assert_eq!(asking.wait_for("c"), "");
    asking.resize(70);
    assert_eq!(asking.wait_for("\x1b[1G\x1b[0Jfirst? abc\x1b[11G"), "");
}

#[test]
fn raw_mode_ends_written_lines_with_a_carriage_return() {
    let asking = Asking::start(|terminal| {
        let mut without = modes(terminal);
        without.c_oflag &= !libc::ONLCR;
        // SAFETY: reads the modes it is given.
        let failed =
            unsafe { libc::tcsetattr(terminal.as_raw_fd(), libc::TCSANOW, &raw const without) };
        assert_eq!(failed, 0);
    });
    assert_ne!(modes(&asking.slave).c_oflag & libc::ONLCR, 0);
}

/// With its output in a pipe the launcher's menu only reads lines: the end of the input leaves
/// the question unanswered, and the process ends without the empty line of a refused one.
#[test]
fn the_end_of_the_input_writes_nothing_when_the_output_is_no_terminal() {
    let install = common::Install::new();
    let root = install.dir.path();
    std::fs::create_dir_all(format!("{root}/project/Assets")).unwrap();
    let (mut master, mut child) = {
        let _spawning = common::spawning();
        let pty = common::pty(80);
        let child = Command::new(install.program())
            .env_clear()
            .envs([
                ("STRADA_ENGINE", "rust"),
                // The app itself: no launcher that would prepare a checkout.
                ("STRADA_NATIVE_ENTRY", "dist"),
                ("HOME", root.as_str()),
                ("PATH", "/nonexistent"),
                ("PROVIDER_CHAIN", "ollama"),
            ])
            .env("STRADA_HOME", format!("{root}/home"))
            .env("UNITY_PROJECT_PATH", format!("{root}/project"))
            .current_dir(&root)
            .stdin(Stdio::from(pty.slave))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        (pty.master, child)
    };
    master.write_all(b"\x04").unwrap();
    let output = common::read_all(child.stdout.take().unwrap());
    assert!(child.wait().unwrap().success());
    let output = String::from_utf8(output).unwrap();
    assert!(output.ends_with("(default: 1): "), "{output:?}");
}
