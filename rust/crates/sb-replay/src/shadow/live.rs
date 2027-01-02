//! A side that keeps running: a daemon. It is started as a run is, a script of the test talks
//! to it (its stdin, its output, its ports) and waits for the state each step needs, and at the
//! end it is told to stop; what it left is gathered as for a run.

use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::group::{self, Group};
use super::{Bench, Crash, Effects, Input, Ran, ShadowError, Side};
use crate::sink::Request;

/// How long a step waits for the state it needs.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// What a stream said so far, read as it comes.
struct Stream {
    said: Arc<Mutex<Vec<u8>>>,
    reader: Option<JoinHandle<()>>,
}

impl Stream {
    fn of(from: Option<impl Read + Send + 'static>) -> Stream {
        let said = Arc::new(Mutex::new(Vec::new()));
        let reader = from.map(|mut from| {
            let said = Arc::clone(&said);
            std::thread::spawn(move || {
                let mut piece = [0u8; 4096];
                while let Ok(read) = from.read(&mut piece) {
                    if read == 0 {
                        break;
                    }
                    said.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .extend(piece.iter().take(read));
                }
            })
        });
        Stream { said, reader }
    }

    fn all(&self) -> Vec<u8> {
        self.said
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Everything, once the stream ended. One that left the process group may hold it open.
    fn end(mut self) -> io::Result<Vec<u8>> {
        if let Some(reader) = self.reader.take() {
            let started = Instant::now();
            while !reader.is_finished() {
                if started.elapsed() > Duration::from_secs(10) {
                    return Err(io::Error::other("a pipe of the process stayed open"));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        Ok(self.all())
    }
}

/// The running side, as a script sees it.
pub struct Running<'a> {
    bench: &'a Bench,
    child: Child,
    /// The process and whatever it started.
    group: Group,
    stdin: Option<ChildStdin>,
    stdout: Stream,
    stderr: Stream,
    /// The file a crash point announces itself in.
    announce: Option<String>,
}

impl Running<'_> {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.stdout.all()).into_owned()
    }

    pub fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.stderr.all()).into_owned()
    }

    /// What the provider sink was sent so far, which stays with it.
    pub fn requests(&self) -> Vec<Request> {
        match &self.bench.sink {
            Some((sink, _)) => sink.peek(),
            None => Vec::new(),
        }
    }

    pub fn type_line(&mut self, text: &str) -> io::Result<()> {
        match &mut self.stdin {
            Some(pipe) => pipe
                .write_all(format!("{text}\n").as_bytes())
                .and_then(|()| pipe.flush()),
            None => Err(io::Error::other("stdin is closed")),
        }
    }

    /// How long a step of this run waits for its state.
    pub fn patience(&self) -> Duration {
        self.bench.patience
    }

    /// The process ended by itself.
    pub fn ended(&mut self) -> io::Result<bool> {
        Ok(self.child.try_wait()?.is_some())
    }

    /// The crash point was reached: the script stops here, and the run is killed.
    pub fn crashed(&self) -> bool {
        self.announce
            .as_ref()
            .is_some_and(|file| Path::new(file).exists())
    }

    /// Waits until `state` holds. A process that ended, or a crash point reached, ends the wait.
    pub fn wait_for(
        &mut self,
        what: &str,
        mut state: impl FnMut(&mut Self) -> bool,
    ) -> Result<(), ShadowError> {
        let started = Instant::now();
        loop {
            if state(self) {
                return Ok(());
            }
            let ended = self.ended()?;
            if ended || self.crashed() || started.elapsed() > self.patience() {
                // Once more: the last words may have come with the end.
                std::thread::sleep(Duration::from_millis(50));
                if state(self) {
                    return Ok(());
                }
                return Err(ShadowError::Hung {
                    stderr: format!(
                        "waiting for {what}{}\nstdout: {}\nstderr: {}",
                        if ended { " (the process ended)" } else { "" },
                        self.stdout(),
                        self.stderr()
                    ),
                });
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// `signal`, such as `-TERM`, to the process itself.
    pub fn signal(&self, signal: &str) -> io::Result<()> {
        std::process::Command::new("/bin/kill")
            .args([signal, &format!("{}", self.child.id())])
            .status()
            .map(drop)
    }
}

impl Drop for Running<'_> {
    /// A script that failed leaves nothing running.
    fn drop(&mut self) {
        let _ = self.group.kill();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Bench {
    /// Both ran in turn from the files of `input`, with `script` talking to each.
    pub fn drive(
        &self,
        side: &Side,
        input: &Input,
        script: impl FnOnce(&mut Running<'_>) -> Result<(), ShadowError>,
    ) -> Result<Effects, ShadowError> {
        self.seed(input)?;
        self.drive_here(side, input, None, script)
    }

    /// [`Bench::drive`] with the process killed at `crash`.
    pub fn drive_to_crash(
        &self,
        side: &Side,
        input: &Input,
        crash: &Crash,
        script: impl FnOnce(&mut Running<'_>) -> Result<(), ShadowError>,
    ) -> Result<Effects, ShadowError> {
        self.seed(input)?;
        self.drive_here(side, input, Some(crash), script)
    }

    /// Drives a side in what is there. The script ends the process (or leaves that to this: a
    /// process still there after it is sent SIGTERM). With `crash`, the process is killed when
    /// it reaches that point.
    pub fn drive_here(
        &self,
        side: &Side,
        input: &Input,
        crash: Option<&Crash>,
        script: impl FnOnce(&mut Running<'_>) -> Result<(), ShadowError>,
    ) -> Result<Effects, ShadowError> {
        self.rewind_sink();
        let announce = self.scratch.join("announce");
        let _ = std::fs::remove_file(&announce);
        let mut child = self.command(side, input, crash, &announce).spawn()?;
        let pid = child.id();
        let group = Group::of(&child)?;
        let mut running = Running {
            bench: self,
            stdin: child.stdin.take(),
            stdout: Stream::of(child.stdout.take()),
            stderr: Stream::of(child.stderr.take()),
            announce: crash.map(|_| announce.clone()),
            child,
            group,
        };
        if !input.stdin.is_empty()
            && let Some(pipe) = &mut running.stdin
        {
            pipe.write_all(&input.stdin)?;
        }
        let said = script(&mut running);
        let mut reached = running.crashed();
        if reached {
            running.group.kill()?;
        } else {
            said?;
            if !running.ended()? {
                running.signal("-TERM")?;
            }
        }
        let started = Instant::now();
        let status = loop {
            if let Some(status) = running.child.try_wait()? {
                break status;
            }
            // A point reached in the teardown: it waits there to be killed.
            if !reached && running.crashed() {
                reached = true;
                running.group.kill()?;
            }
            if started.elapsed() > self.timeout {
                return Err(ShadowError::Hung {
                    stderr: format!(
                        "after SIGTERM; stdout: {}\nstderr: {}",
                        running.stdout(),
                        running.stderr()
                    ),
                });
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let left_running = !reached && running.group.end()?;
        let stdout = std::mem::replace(&mut running.stdout, Stream::of(None::<io::Empty>)).end()?;
        let stderr = std::mem::replace(&mut running.stderr, Stream::of(None::<io::Empty>)).end()?;
        if let Some(crash) = crash
            && !reached
        {
            return Err(ShadowError::NotReached {
                point: format!("{} #{}", crash.at, crash.nth),
                stderr: String::from_utf8_lossy(&stderr).into_owned(),
            });
        }
        let stopped_at = match crash {
            Some(_) => Some(std::fs::read_to_string(&announce)?),
            None => None,
        };
        drop(running);
        self.effects(Ran {
            pid,
            exit: group::exit(status, reached),
            stdout,
            stderr,
            stopped_at,
            left_running,
        })
    }

    /// Keeps the files both sides are given, as they are now, under `name`.
    pub fn snapshot(&self, name: &str) -> io::Result<()> {
        copy_tree(
            &self.root(),
            &self.scratch.join(&format!("snapshot-{name}")),
        )
    }

    /// The files of a snapshot in place of those there are, times and modes as they were.
    pub fn restore(&self, name: &str) -> io::Result<()> {
        copy_tree(
            &self.scratch.join(&format!("snapshot-{name}")),
            &self.root(),
        )
    }
}

/// `cp -Rp`: links stay links, times and modes stay.
fn copy_tree(from: &str, to: &str) -> io::Result<()> {
    if Path::new(to).exists() {
        crate::temp::remove_tree(Path::new(to))?;
    }
    let status = std::process::Command::new("/bin/cp")
        .args(["-Rp", from, to])
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("cp {from} {to}")))
    }
}
