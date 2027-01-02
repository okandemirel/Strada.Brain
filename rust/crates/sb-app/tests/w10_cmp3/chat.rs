//! The fake chat server as the scripts see it: started for each run, told what to do, and asked
//! what the daemon sent it. Both daemons talk to it over loopback.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use sb_js::json::{self, Value};
use sb_replay::shadow::{Running, ShadowError, Side};

use super::world;

pub struct Fake {
    child: Child,
    pub port: u16,
}

impl Fake {
    pub fn start() -> Fake {
        let mut child = Command::new(format!("{}/node", world::node_folder()))
            .arg(format!("{}/chat/server.mjs", dir()))
            .stdout(Stdio::piped())
            .spawn()
            .expect("node");
        let mut line = String::new();
        BufReader::new(child.stdout.take().expect("piped"))
            .read_line(&mut line)
            .expect("the port");
        let port = line.trim().parse().expect("a port");
        Fake { child, port }
    }

    fn call(&self, path: &str, body: &str) -> Value {
        let mut socket = TcpStream::connect(("127.0.0.1", self.port)).expect("the fake");
        write!(
            socket,
            "POST {path} HTTP/1.1\r\nhost: fake\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
        .expect("sent");
        let mut answer = String::new();
        socket.read_to_string(&mut answer).expect("an answer");
        let (_, text) = answer.split_once("\r\n\r\n").expect("a body");
        json::parse(text).expect("JSON")
    }

    /// `order` is the server's `act`.
    pub fn tell(&self, order: &str) -> Value {
        self.call("/_do", order)
    }

    /// Every call the daemon made, one line each.
    pub fn log(&self) -> Vec<String> {
        self.call("/_log", "")
            .as_array()
            .expect("an array")
            .iter()
            .map(|entry| json::stringify(entry).expect("JSON"))
            .collect()
    }

    /// Waits until the log satisfies `wanted`.
    pub fn until(
        &self,
        running: &mut Running<'_>,
        what: &str,
        wanted: impl Fn(&[String]) -> bool,
    ) -> Result<(), ShadowError> {
        let started = Instant::now();
        loop {
            let log = self.log();
            if wanted(&log) {
                return Ok(());
            }
            if started.elapsed() > running.patience() || running.ended()? {
                return Err(ShadowError::Hung {
                    stderr: format!(
                        "waiting for {what}; calls:\n{}\nstdout: {}\nstderr: {}",
                        log.join("\n"),
                        running.stdout(),
                        running.stderr()
                    ),
                });
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn dir() -> String {
    format!("{}/tests/w10_cmp3", env!("CARGO_MANIFEST_DIR"))
}

/// Whether `side` is the original.
pub fn is_original(side: &Side) -> bool {
    side.program == world::original().program
}

/// The original is also told to look its services up at the fake.
pub fn redirected(side: Side) -> Side {
    if !is_original(&side) {
        return side;
    }
    side.env(
        "NODE_OPTIONS",
        format!("--import=file://{}/chat/redirect.mjs", dir()),
    )
}

/// The calls of `log` that a poll did not make, in their order, without a typing note said twice
/// in a row (it repeats with the clock), then each kind of poll once: how often a daemon
/// asks for news hangs on timing.
pub fn frames(log: &[String], poll: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut polls: Vec<String> = Vec::new();
    for line in log {
        // The question's id is random and a command's duration is measured.
        let line = &masked(
            &masked(line, "confirm_", "<id>", |c| c.is_ascii_hexdigit()),
            "Duration: ",
            "<ms>",
            |c| c.is_ascii_digit(),
        );
        if line.contains(poll) {
            if !polls.contains(line) {
                polls.push(line.clone());
            }
        } else if !(line.contains("sendChatAction") && out.last() == Some(line)) {
            out.push(line.clone());
        }
    }
    out.extend(polls);
    out
}

/// `text` with each run of `of` characters after `after` written as `name`.
fn masked(text: &str, after: &str, name: &str, of: impl Fn(char) -> bool) -> String {
    let mut parts = text.split(after);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let rest = part.trim_start_matches(&of);
        out.push_str(after);
        if rest.len() < part.len() {
            out.push_str(name);
        }
        out.push_str(rest);
    }
    out
}
