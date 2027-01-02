//! The server side of `ws` 8.23.4 as the web channel configures it: no compression, a payload
//! limit, UTF-8 checked, pings answered.

use super::super::node_bytes::byte_len;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_rt::{TimerHandle, set_timeout, start};
use sha1::{Digest, Sha1};

use super::http::{ConnectionGuard, Request, status_text};
use super::sock::Sock;
use crate::channels::web::node_bytes::base64;

const CLOSE_TIMEOUT_MS: f64 = 30_000.0;
const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// What a socket tells its server.
pub trait WsEvents {
    /// `'message'`.
    fn message(&self, data: Vec<u8>);
    /// `'pong'`.
    fn pong(&self);
    /// `'close'` and `'error'`.
    fn gone(&self);
    /// `'error'` with its message, for a listener that tells it from `'close'`.
    fn error(&self, message: &str) {
        let _ = message;
        self.gone();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadyState {
    Open,
    Closing,
    Closed,
}

struct Inner {
    sock: Sock,
    state: Cell<ReadyState>,
    frame_sent: Cell<bool>,
    frame_received: Cell<bool>,
    errored: Cell<bool>,
    close_timer: RefCell<Option<TimerHandle>>,
    max_payload: u64,
}

/// A `WebSocket`. Clones are the same socket.
#[derive(Clone)]
pub struct WsSocket(Rc<Inner>);

/// `abortHandshake`.
fn abort_handshake(sock: &Sock, code: u16, message: Option<&str>, extra: &[(&str, &str)]) {
    let message = message.unwrap_or_else(|| status_text(code));
    let mut out = format!(
        "HTTP/1.1 {code} {}\r\nConnection: close\r\nContent-Type: text/html\r\nContent-Length: {}\r\n",
        status_text(code),
        byte_len(message)
    );
    for (name, value) in extra {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(message);
    sock.write(out.as_bytes());
    sock.end();
}

/// The `Sec-WebSocket-Protocol` list: the first one, or `Err` where the header is refused.
fn subprotocol(header: &str) -> Result<Option<String>, ()> {
    let mut seen: Vec<&str> = Vec::new();
    for part in header.split(',') {
        let name = part.trim_matches([' ', '\t']);
        let token = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c));
        if !token || seen.contains(&name) {
            return Err(());
        }
        seen.push(name);
    }
    Ok(seen.first().map(|s| (*s).to_owned()))
}

/// `handleUpgrade`: writes the 101, or the refusal and answers `None`.
pub fn handle_upgrade(
    request: &Request,
    sock: &Sock,
    max_payload: u64,
    verify_client: impl FnOnce(&Request) -> bool,
) -> Option<WsSocket> {
    handle_upgrade_at(request, sock, max_payload, None, verify_client)
}

/// [`handle_upgrade`] for a server made with a `path`.
pub fn handle_upgrade_at(
    request: &Request,
    sock: &Sock,
    max_payload: u64,
    path: Option<&str>,
    verify_client: impl FnOnce(&Request) -> bool,
) -> Option<WsSocket> {
    let refuse = |code: u16, message: &str| {
        abort_handshake(sock, code, Some(message), &[]);
        None
    };
    if request.method != "GET" {
        abort_handshake(sock, 405, Some("Invalid HTTP method"), &[("Allow", "GET")]);
        return None;
    }
    if !request
        .header("upgrade")
        .is_some_and(|u| u.eq_ignore_ascii_case("websocket"))
    {
        return refuse(400, "Invalid Upgrade header");
    }
    let key = request.header("sec-websocket-key").filter(|key| {
        byte_len(key) == 24
            && key.ends_with("==")
            && key
                .bytes()
                .take(22)
                .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
    });
    let Some(key) = key else {
        return refuse(400, "Missing or invalid Sec-WebSocket-Key header");
    };
    let version = request.header("sec-websocket-version");
    if !matches!(version.as_deref(), Some("13" | "8")) {
        abort_handshake(
            sock,
            400,
            Some("Missing or invalid Sec-WebSocket-Version header"),
            &[("Sec-WebSocket-Version", "13, 8")],
        );
        return None;
    }
    // `shouldHandle`: the target up to its query. `abortHandshake(socket, 400)`.
    let pathname = request.url.split('?').next().unwrap_or_default();
    if path.is_some_and(|path| pathname != path) {
        abort_handshake(sock, 400, None, &[]);
        return None;
    }
    let protocol = match request.header("sec-websocket-protocol") {
        Some(header) => match subprotocol(&header) {
            Ok(protocol) => protocol,
            Err(()) => return refuse(400, "Invalid Sec-WebSocket-Protocol header"),
        },
        None => None,
    };
    if !verify_client(request) {
        abort_handshake(sock, 401, None, &[]);
        return None;
    }
    let accept = base64(&Sha1::digest(format!("{key}{GUID}").as_bytes()));
    let mut out = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n"
    );
    if let Some(protocol) = protocol {
        out.push_str(&format!("Sec-WebSocket-Protocol: {protocol}\r\n"));
    }
    out.push_str("\r\n");
    sock.write(out.as_bytes());
    Some(WsSocket(Rc::new(Inner {
        sock: sock.clone(),
        state: Cell::new(ReadyState::Open),
        frame_sent: Cell::new(false),
        frame_received: Cell::new(false),
        errored: Cell::new(false),
        close_timer: RefCell::default(),
        max_payload,
    })))
}

/// `maxFragments`: of one message.
const MAX_FRAGMENTS: usize = 16 * 1024;
/// `maxBufferedChunks`: reads of the socket that one frame may wait in.
const MAX_BUFFERED_CHUNKS: usize = 256 * 1024;

/// The message being assembled.
#[derive(Default)]
struct Assembly {
    /// The reads the next frame has waited in.
    chunks: usize,
    /// The opcode of the first fragment, 0 when none.
    fragmented: u8,
    fragments: usize,
    total: u64,
    data: Vec<u8>,
}

impl Assembly {
    fn waits_too_long(&self) -> bool {
        self.chunks > MAX_BUFFERED_CHUNKS
    }
}

enum Step {
    /// More bytes are needed.
    Wait,
    Continue,
    /// A protocol error: the close code and the message of the error `ws` emits.
    Fail(u16, String),
    /// The peer's close frame: its code, 1005 when it carries none, and reason.
    Conclude(u16, Vec<u8>),
}

const TOO_LARGE: &str = "Max payload size exceeded";

fn fail(code: u16, message: &str) -> Step {
    Step::Fail(code, message.to_owned())
}

fn invalid_frame(message: &str) -> Step {
    fail(1002, &format!("Invalid WebSocket frame: {message}"))
}

fn invalid_utf8() -> Step {
    fail(1007, "Invalid WebSocket frame: invalid UTF-8 sequence")
}

fn valid_status_code(code: u16) -> bool {
    matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999)
}

impl WsSocket {
    /// Same object: `a === b`.
    pub fn same(&self, other: &WsSocket) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// `readyState === 1`.
    pub fn is_open(&self) -> bool {
        self.0.state.get() == ReadyState::Open
    }

    fn write_frame(&self, opcode: u8, payload: &[u8]) {
        let mut out = vec![0x80 | opcode];
        let length = payload.len();
        if length < 126 {
            out.push(length as u8);
        } else if length < 65_536 {
            out.push(126);
            out.extend((length as u16).to_be_bytes());
        } else {
            out.push(127);
            out.extend((length as u64).to_be_bytes());
        }
        out.extend_from_slice(payload);
        self.0.sock.write(&out);
    }

    /// `ws.send(text)`: nothing once the socket is closing.
    pub fn send(&self, text: &str) {
        if self.is_open() {
            self.write_frame(1, text.as_bytes());
        }
    }

    pub fn ping(&self) {
        if self.is_open() {
            self.write_frame(9, b"");
        }
    }

    /// `ws.close(code, reason)`.
    pub fn close(&self, code: Option<u16>, reason: &[u8]) {
        match self.0.state.get() {
            ReadyState::Closed => {}
            ReadyState::Closing => {
                if self.0.frame_sent.get() && (self.0.frame_received.get() || self.0.errored.get())
                {
                    self.0.sock.end();
                }
            }
            ReadyState::Open => {
                let mut payload = Vec::new();
                if let Some(code) = code {
                    payload.extend(code.to_be_bytes());
                    payload.extend_from_slice(reason);
                }
                self.write_frame(8, &payload);
                self.0.state.set(ReadyState::Closing);
                let sock = self.0.sock.clone();
                let timer = set_timeout(CLOSE_TIMEOUT_MS, move || sock.destroy());
                *self.0.close_timer.borrow_mut() = Some(timer);
                self.0.frame_sent.set(true);
                if self.0.frame_received.get() || self.0.errored.get() {
                    self.0.sock.end();
                }
            }
        }
    }

    /// `ws.terminate()`.
    pub fn terminate(&self) {
        if self.0.state.get() != ReadyState::Closed {
            self.0.state.set(ReadyState::Closing);
            self.0.sock.destroy();
        }
    }

    /// One frame off `buffer`.
    fn step(&self, buffer: &mut Vec<u8>, message: &mut Assembly, events: &dyn WsEvents) -> Step {
        let (Some(&first), Some(&second)) = (buffer.first(), buffer.get(1)) else {
            return Step::Wait;
        };
        if first & 0x30 != 0 {
            return invalid_frame("RSV2 and RSV3 must be clear");
        }
        if first & 0x40 != 0 {
            return invalid_frame("RSV1 must be clear");
        }
        let fin = first & 0x80 != 0;
        let mut opcode = first & 0x0f;
        let short = second & 0x7f;
        match opcode {
            0 => {
                if message.fragmented == 0 {
                    return invalid_frame("invalid opcode 0");
                }
                opcode = message.fragmented;
            }
            1 | 2 => {
                if message.fragmented != 0 {
                    return invalid_frame(&format!("invalid opcode {opcode}"));
                }
            }
            8..=10 => {
                if !fin {
                    return invalid_frame("FIN must be set");
                }
                if short > 125 || (opcode == 8 && short == 1) {
                    return invalid_frame(&format!("invalid payload length {short}"));
                }
            }
            _ => return invalid_frame(&format!("invalid opcode {opcode}")),
        }
        if second & 0x80 == 0 {
            return invalid_frame("MASK must be set");
        }
        let (length, header) = match short {
            126 => match buffer.get(2..4) {
                Some(&[a, b]) => (u64::from(u16::from_be_bytes([a, b])), 4),
                _ => return Step::Wait,
            },
            127 => match buffer.get(2..10).and_then(|b| <[u8; 8]>::try_from(b).ok()) {
                Some(bytes) => {
                    let length = u64::from_be_bytes(bytes);
                    if length >> 32 > (1 << 21) - 1 {
                        let text = "Unsupported WebSocket frame: payload length > 2^53 - 1";
                        return fail(1009, text);
                    }
                    (length, 10)
                }
                None => return Step::Wait,
            },
            short => (u64::from(short), 2),
        };
        if length > 0 && opcode < 8 && message.total.saturating_add(length) > self.0.max_payload {
            return fail(1009, TOO_LARGE);
        }
        let Some(mask) = buffer
            .get(header..header + 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
        else {
            return Step::Wait;
        };
        let Ok(length) = usize::try_from(length) else {
            return fail(1009, TOO_LARGE);
        };
        let end = header + 4 + length;
        if buffer.len() < end {
            return Step::Wait;
        }
        let mut data: Vec<u8> = buffer.drain(..end).skip(header + 4).collect();
        for (i, byte) in data.iter_mut().enumerate() {
            *byte ^= mask.get(i % 4).copied().unwrap_or_default();
        }
        match opcode {
            8 => {
                let Some(code) = data.get(..2).and_then(|b| <[u8; 2]>::try_from(b).ok()) else {
                    return Step::Conclude(1005, Vec::new());
                };
                let code = u16::from_be_bytes(code);
                if !valid_status_code(code) {
                    return invalid_frame(&format!("invalid status code {code}"));
                }
                let reason = data.split_off(2);
                if std::str::from_utf8(&reason).is_err() {
                    return invalid_utf8();
                }
                return Step::Conclude(code, reason);
            }
            9 => {
                if self.is_open() {
                    self.write_frame(10, &data);
                }
            }
            10 => events.pong(),
            _ => {
                message.fragments += 1;
                if message.fragments > MAX_FRAGMENTS {
                    return fail(1008, "Too many message fragments");
                }
                if !fin && message.fragmented == 0 {
                    message.fragmented = opcode;
                }
                message.total += length as u64;
                message.data.append(&mut data);
                if fin {
                    let done = std::mem::take(message);
                    if opcode == 1 && std::str::from_utf8(&done.data).is_err() {
                        return invalid_utf8();
                    }
                    events.message(done.data);
                }
            }
        }
        Step::Continue
    }

    /// Reads the socket until it closes; `head` is what came with the upgrade request.
    pub fn run(&self, events: Rc<dyn WsEvents>, head: Vec<u8>, guard: ConnectionGuard) {
        let ws = self.clone();
        drop(start(async move {
            let mut buffer = head;
            let mut message = Assembly::default();
            let mut listening = true;
            loop {
                while listening {
                    let step = if message.waits_too_long() {
                        fail(1008, "Too many buffered chunks")
                    } else {
                        ws.step(&mut buffer, &mut message, events.as_ref())
                    };
                    match step {
                        Step::Wait => break,
                        // What is left came with the last read.
                        Step::Continue => message.chunks = usize::from(!buffer.is_empty()),
                        Step::Fail(code, text) => {
                            listening = false;
                            ws.0.errored.set(true);
                            ws.close(Some(code), b"");
                            events.error(&text);
                        }
                        Step::Conclude(code, reason) => {
                            listening = false;
                            ws.0.frame_received.set(true);
                            ws.close((code != 1005).then_some(code), &reason);
                        }
                    }
                }
                let Some(bytes) = ws.0.sock.read().await else {
                    break;
                };
                if listening {
                    buffer.extend(bytes);
                    message.chunks += 1;
                }
            }
            ws.0.state.set(ReadyState::Closing);
            ws.0.sock.end();
            if let Some(timer) = ws.0.close_timer.borrow_mut().take() {
                timer.clear();
            }
            ws.0.state.set(ReadyState::Closed);
            events.gone();
            drop(guard);
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_waits_in_so_many_reads_and_no_more() {
        let mut message = Assembly {
            chunks: 256 * 1024,
            ..Assembly::default()
        };
        assert!(!message.waits_too_long());
        message.chunks += 1;
        assert!(message.waits_too_long());
    }
}
