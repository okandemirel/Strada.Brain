//! A smoke child and what it has printed.

use std::fmt;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use sb_log::runtime_paths::Env;

use crate::scripts::support;

/// What `waitFor` looks for: a text, or one of the script's two patterns.
#[derive(Clone, Copy, Debug)]
pub enum Pattern<'a> {
    Text(&'a str),
    /// `/you> /`.
    Prompt,
    /// `/autonomy write completed\./i`.
    AutonomyWritten,
}

impl Pattern<'_> {
    /// The byte offset of the first match at or after `from`.
    pub fn find(&self, output: &str, from: usize) -> Option<usize> {
        let slice = output.get(from..).unwrap_or_default();
        let at = match self {
            Pattern::Text(text) => slice.find(text),
            Pattern::Prompt => slice.find("you> "),
            // Without the `u` flag only ASCII letters fold onto ASCII ones.
            Pattern::AutonomyWritten => {
                slice.to_ascii_lowercase().find("autonomy write completed.")
            }
        };
        at.map(|at| from + at)
    }
}

impl fmt::Display for Pattern<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Pattern::Text(text) => text,
            Pattern::Prompt => "/you> /",
            Pattern::AutonomyWritten => r"/autonomy write completed\./i",
        })
    }
}

pub struct CliSession {
    child: Child,
    output: Arc<Mutex<String>>,
    readers: Vec<JoinHandle<()>>,
    exited: Option<(Option<i32>, Option<String>)>,
    /// Whether the `exit` event has been told: it is told once, to whoever waits then.
    told: bool,
}

fn keep(output: &Arc<Mutex<String>>, mut from: impl Read + Send + 'static) -> JoinHandle<()> {
    let output = Arc::clone(output);
    std::thread::spawn(move || {
        let mut chunk = [0_u8; 65536];
        loop {
            let n = match from.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            let text = String::from_utf8_lossy(chunk.get(..n).unwrap_or_default()).into_owned();
            output
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push_str(&text);
        }
    })
}

impl CliSession {
    /// `spawn(program, args, { cwd, env })` with every stream piped.
    pub fn start(program: &str, args: &[&str], cwd: &str, env: &Env) -> Result<Self, String> {
        let mut child = Command::new(program)
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .envs(support::node_child_env(
                env.iter().map(|(k, v)| (k.clone(), v.clone())),
            ))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("spawn {program} {}", sb_log::node_fs::reason(&e)))?;
        let output = Arc::new(Mutex::new(String::new()));
        let mut readers = Vec::new();
        if let Some(out) = child.stdout.take() {
            readers.push(keep(&output, out));
        }
        if let Some(err) = child.stderr.take() {
            readers.push(keep(&output, err));
        }
        Ok(Self {
            child,
            output,
            readers,
            exited: None,
            told: false,
        })
    }

    pub fn output(&self) -> String {
        self.output
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// `output.length`, in the bytes the offsets here count.
    // An offset into the collected output: nothing outside sees it.
    #[allow(clippy::disallowed_methods)]
    pub fn length(&self) -> usize {
        self.output().len()
    }

    /// `output.slice(from)`.
    pub fn since(&self, from: usize) -> String {
        self.output().get(from..).unwrap_or_default().to_owned()
    }

    fn poll(&mut self) -> bool {
        if self.exited.is_none()
            && let Ok(Some(status)) = self.child.try_wait()
        {
            self.exited = Some(support::exit_of(status));
            // What the child wrote before it ended is read before the exit is told.
            let started = Instant::now();
            while !self.readers.iter().all(JoinHandle::is_finished)
                && started.elapsed() < Duration::from_millis(500)
            {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        self.exited.is_some()
    }

    /// `await wait(ms)`, in which an exit is told to nobody.
    pub fn pause(&mut self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
        self.told |= self.poll();
    }

    pub fn wait_for(
        &mut self,
        pattern: Pattern,
        timeout_ms: u64,
        from: usize,
    ) -> Result<(), String> {
        if pattern.find(&self.output(), from).is_some() {
            return Ok(());
        }
        let started = Instant::now();
        loop {
            let gone = self.poll();
            if pattern.find(&self.output(), from).is_some() {
                return Ok(());
            }
            // Told before, it is not told again: such a wait runs out its time.
            if gone && !std::mem::replace(&mut self.told, true) {
                let (code, signal) = self.exited.clone().unwrap_or_default();
                return Err(format!(
                    "Process exited before pattern {pattern} appeared (code={}, signal={}).\n\nOutput:\n{}",
                    support::or_null(code.as_ref()),
                    support::or_null(signal.as_ref()),
                    self.since(from)
                ));
            }
            if started.elapsed() >= Duration::from_millis(timeout_ms) {
                return Err(format!(
                    "Timed out waiting for {pattern}.\n\nOutput:\n{}",
                    self.since(from)
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn send_line(&mut self, line: &str) {
        if let Some(stdin) = &mut self.child.stdin {
            // A child that is gone shows in the wait that follows.
            let _ = stdin
                .write_all(format!("{line}\n").as_bytes())
                .and_then(|()| stdin.flush());
        }
    }

    /// `child.exitCode !== null`: a child a signal ended has none.
    fn has_code(&self) -> bool {
        self.told && matches!(self.exited, Some((Some(_), _)))
    }

    pub fn wait_for_exit(&mut self, timeout_ms: u64) -> Result<(), String> {
        if self.has_code() {
            return Ok(());
        }
        let started = Instant::now();
        loop {
            if self.poll() && !std::mem::replace(&mut self.told, true) {
                return Ok(());
            }
            if started.elapsed() >= Duration::from_millis(timeout_ms) {
                return Err(format!(
                    "Process did not exit within {timeout_ms}ms.\n\nOutput:\n{}",
                    self.output()
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn close(&mut self) -> Result<(), String> {
        self.close_within(15_000, 10_000)
    }

    fn close_within(&mut self, quit_ms: u64, interrupt_ms: u64) -> Result<(), String> {
        if self.has_code() {
            return Ok(());
        }
        self.send_line("quit");
        if let Err(error) = self.wait_for_exit(quit_ms) {
            #[cfg(unix)]
            if self.exited.is_none() {
                support::send_signal(self.child.id(), libc::SIGINT);
            }
            #[cfg(not(unix))]
            let _ = self.child.kill();
            self.wait_for_exit(interrupt_ms).map_err(|_| error)?;
        }
        Ok(())
    }
}

impl Drop for CliSession {
    fn drop(&mut self) {
        // The original's process ends with the session still open only by throwing.
        if self.exited.is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
