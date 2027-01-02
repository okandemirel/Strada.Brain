//! A console that keeps what it is told, and a launcher of an install in a scratch folder.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, dead_code)]

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io;
use std::rc::Rc;

use sb_launcher::scripts::source_launcher::{Console, Launcher};
use sb_log::runtime_paths::{Env, Platform};

#[derive(Default)]
pub struct Said {
    pub events: RefCell<Vec<(String, String)>>,
    pub tty: std::cell::Cell<bool>,
    /// What standard input gives, one read each; `None` is a read that fails.
    pub input: RefCell<VecDeque<Option<String>>>,
}

impl Said {
    pub fn lines(&self) -> String {
        let events = self.events.borrow();
        events
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn note(&self, kind: &str, text: &str) {
        self.events
            .borrow_mut()
            .push((kind.to_owned(), text.to_owned()));
    }
}

impl Console for Said {
    fn log(&self, line: &str) {
        self.note("log", line);
    }

    fn error(&self, line: &str) {
        self.note("error", line);
    }

    fn write(&self, text: &str) {
        self.note("write", text);
    }

    fn is_tty(&self) -> bool {
        self.tty.get()
    }

    fn read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        match self.input.borrow_mut().pop_front() {
            None => Ok(0),
            Some(None) => Err(io::Error::from(io::ErrorKind::WouldBlock)),
            Some(Some(text)) => {
                let bytes = text.as_bytes();
                buffer[..bytes.len()].copy_from_slice(bytes);
                Ok(bytes.len())
            }
        }
    }
}

pub fn env(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// A launcher whose install is `root`, on Linux, with git and npm found on this `PATH`.
pub fn launcher(root: &str, said: &Rc<Said>) -> Launcher {
    let mut launcher = Launcher::from_process(root.to_owned(), "node".to_owned());
    let path = std::env::var("PATH").unwrap();
    launcher.env = env(&[("PATH", &path), ("HOME", &format!("{root}/no-home"))]);
    launcher.home_dir = format!("{root}/no-home");
    launcher.platform = Platform::Posix;
    launcher.console = said.clone();
    launcher
}

/// Runs `command` to its end, with a limit of four minutes: how it left, and what it printed on
/// both streams.
#[cfg(windows)]
pub fn finished(mut command: std::process::Command) -> (std::process::ExitStatus, String) {
    let child = command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let (done, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(child.wait_with_output()));
    let output = ended
        .recv_timeout(std::time::Duration::from_secs(240))
        .expect("the program did not end")
        .unwrap();
    let mut said = String::from_utf8_lossy(&output.stdout).into_owned();
    said.push_str(&String::from_utf8_lossy(&output.stderr));
    (output.status, said)
}
