//! The scripted inbound messages: a web client of the daemon, and what it received.

use std::time::{Duration, Instant};

use sb_js::JsString;
use sb_replay::shadow::{Frame, PATIENCE, Running, ShadowError, WebSocket};

/// How long nothing has to happen for the daemon to count as at rest.
const QUIET: Duration = Duration::from_secs(3);

/// `SB_QUIET_MS` shortens it for a long sweep, whose differences are then run again without.
fn quiet() -> Duration {
    let asked = std::env::var("SB_QUIET_MS")
        .ok()
        .and_then(|ms| ms.parse().ok());
    asked.map_or(QUIET, Duration::from_millis)
}

pub struct Web {
    socket: WebSocket,
    /// Every frame of the server, in order.
    pub frames: Vec<String>,
}

fn failed(what: &str, running: &Running<'_>) -> ShadowError {
    ShadowError::Hung {
        stderr: format!(
            "{what}\nstdout: {}\nstderr: {}",
            running.stdout(),
            running.stderr()
        ),
    }
}

/// Waits until the daemon's output and its provider requests stop growing.
pub fn settle(running: &mut Running<'_>) -> Result<(), ShadowError> {
    let mut seen = (0, 0);
    let mut since = Instant::now();
    running.wait_for("the daemon at rest", |r| {
        let now = (r.stdout().len(), r.requests().len());
        if now != seen {
            seen = now;
            since = Instant::now();
        }
        since.elapsed() > quiet()
    })
}

impl Web {
    /// Connects when the port answers, and identifies itself.
    pub fn open(running: &mut Running<'_>, port: u16) -> Result<Web, ShadowError> {
        Web::open_as(running, port, r#"{"type":"session_init"}"#)
    }

    /// As [`Web::open`], identifying itself with `init` (a browser that comes back).
    pub fn open_as(
        running: &mut Running<'_>,
        port: u16,
        init: &str,
    ) -> Result<Web, ShadowError> {
        let mut socket = None;
        let mut last = String::new();
        running
            .wait_for("the web port", |_| match WebSocket::connect(port, "/ws") {
                Ok(found) => {
                    socket = Some(found);
                    true
                }
                Err(e) => {
                    last = e.to_string();
                    false
                }
            })
            .map_err(|e| failed(&format!("{e}; last: {last}"), running))?;
        let Some(socket) = socket else {
            return Err(failed("no socket", running));
        };
        let mut web = Web {
            socket,
            frames: Vec::new(),
        };
        web.send(init, running)?;
        web.until(running, "the identity", |f| f.contains("\"profileToken\""))?;
        Ok(web)
    }

    pub fn send(&mut self, frame: &str, running: &Running<'_>) -> Result<(), ShadowError> {
        self.socket
            .send_text(frame)
            .map_err(|e| failed(&format!("sending: {e}"), running))
    }

    pub fn say(
        &mut self,
        text: &JsString,
        id: &str,
        running: &Running<'_>,
    ) -> Result<(), ShadowError> {
        let frame = format!(
            r#"{{"type":"message","text":{},"clientMessageId":{}}}"#,
            sb_js::json::stringify(&text.clone().into()).unwrap(),
            super::world::quoted(id)
        );
        self.send(&frame, running)
    }

    fn take(&mut self, wait: Duration) -> std::io::Result<bool> {
        Ok(match self.socket.next(wait)? {
            Some(Frame::Text(text)) => {
                self.frames.push(text);
                true
            }
            Some(other) => {
                self.frames.push(format!("{other:?}"));
                true
            }
            None => false,
        })
    }

    /// Reads until a frame that has not been looked at satisfies `wanted`.
    pub fn until(
        &mut self,
        running: &mut Running<'_>,
        what: &str,
        wanted: impl Fn(&str) -> bool,
    ) -> Result<String, ShadowError> {
        let started = Instant::now();
        let mut at = self.frames.len();
        loop {
            while at < self.frames.len() {
                if let Some(found) = self.frames.get(at).filter(|f| wanted(f)) {
                    return Ok(found.clone());
                }
                at += 1;
            }
            if started.elapsed() > PATIENCE || running.crashed() {
                return Err(failed(
                    &format!("waiting for {what}; frames: {:?}", self.frames),
                    running,
                ));
            }
            self.take(Duration::from_millis(50))
                .map_err(|e| failed(&format!("waiting for {what}: {e}"), running))?;
        }
    }

    /// Reads whatever arrives until the daemon is at rest.
    pub fn rest(&mut self, running: &mut Running<'_>) -> Result<(), ShadowError> {
        settle(running)?;
        while self
            .take(Duration::from_millis(500))
            .map_err(|e| failed(&format!("reading: {e}"), running))?
        {}
        Ok(())
    }
}
