//! `Client`, `frame` and `exchange` of the recorder.

use std::cell::{Cell, RefCell};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::rc::Rc;

use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

/// Waits until `done`, letting the sockets and the server run.
pub async fn until(what: &str, done: impl Fn() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "timed out waiting for {what}"
        );
        sb_rt::sleep(1.0).await;
    }
}

/// A masked client frame; `first` is the whole first byte.
pub fn frame(first: u8, payload: &[u8]) -> Vec<u8> {
    let length = payload.len();
    let mut out = vec![first];
    if length < 126 {
        out.push(0x80 | length as u8);
    } else if length < 65_536 {
        out.push(0x80 | 126);
        out.extend((length as u16).to_be_bytes());
    } else {
        out.push(0x80 | 127);
        out.extend((length as u64).to_be_bytes());
    }
    let key = [1_u8, 2, 3, 4];
    out.extend(key);
    out.extend(payload.iter().enumerate().map(|(i, b)| b ^ key[i & 3]));
    out
}

/// `"Date: …"` as `"Date: D"`, everywhere.
pub fn mask_date(text: &str) -> String {
    let mut parts = text.split("Date: ");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str("Date: D");
        out.push_str(&part[part.find('\r').unwrap_or(part.len())..]);
    }
    out
}

/// The number after `key` as `"mask"`: the first one, or the one that ends the text.
fn mask_number(text: String, key: &str, mask: &str, last: bool) -> String {
    let found = if last {
        text.rfind(key)
    } else {
        text.find(key)
    };
    let Some(at) = found else { return text };
    let from = at + key.len();
    let digits = text[from..].bytes().take_while(u8::is_ascii_digit).count();
    let fits = if last {
        digits == 13 && text[from..].starts_with("1800") && &text[from + digits..] == "}"
    } else {
        digits > 0
    };
    if !fits {
        return text;
    }
    format!("{}{mask}{}", &text[..from], &text[from + digits..])
}

#[derive(Default)]
pub struct State {
    buffer: Vec<u8>,
    pub got: Vec<String>,
    pub upgraded: bool,
    pub ended: bool,
    pub pongs: usize,
    closes: bool,
    /// Leaves a close frame unanswered.
    pub mute: bool,
}

#[derive(Clone)]
pub struct Client {
    pub state: Rc<RefCell<State>>,
    socket: Rc<TcpStream>,
    writing: Rc<Cell<bool>>,
}

impl Client {
    pub fn connect(port: u16) -> Self {
        let socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket.set_nonblocking(true).unwrap();
        let mut reader = tokio::net::TcpStream::from_std(socket.try_clone().unwrap()).unwrap();
        let client = Self {
            state: Rc::default(),
            socket: Rc::new(socket),
            writing: Rc::default(),
        };
        let reading = client.clone();
        drop(sb_rt::start(async move {
            let mut chunk = [0_u8; 65_536];
            loop {
                match reader.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => reading.parse(&chunk[..n]).await,
                }
            }
            reading.finish("eof");
        }));
        client
    }

    pub async fn write(&self, mut bytes: &[u8]) {
        // Whole writes, one after the other: the reader answers a close by itself.
        while self.writing.replace(true) {
            sb_rt::sleep(1.0).await;
        }
        let started = std::time::Instant::now();
        while !bytes.is_empty() {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(60),
                "write"
            );
            match (&*self.socket).write(bytes) {
                Ok(n) => bytes = &bytes[n..],
                Err(e) if e.kind() == ErrorKind::WouldBlock => sb_rt::sleep(1.0).await,
                Err(_) => break,
            }
        }
        self.writing.set(false);
    }

    fn finish(&self, what: &str) {
        let mut state = self.state.borrow_mut();
        if !state.ended {
            state.ended = true;
            state.got.push(what.to_owned());
            let _ = self.socket.shutdown(Shutdown::Write);
        }
    }

    /// `socket.destroy()`.
    pub fn destroy(&self) {
        self.state.borrow_mut().ended = true;
        let _ = self.socket.shutdown(Shutdown::Both);
    }

    async fn parse(&self, chunk: &[u8]) {
        self.state.borrow_mut().buffer.extend_from_slice(chunk);
        loop {
            let echo = {
                let mut state = self.state.borrow_mut();
                match take(&mut state) {
                    Some(echo) => echo,
                    None => return,
                }
            };
            let echo = echo.filter(|_| !self.state.borrow().mute);
            if let Some(payload) = echo {
                self.write(&frame(0x88, &payload)).await;
            }
        }
    }

    pub fn has_close(&self) -> bool {
        self.state.borrow().closes
    }
}

/// One head or frame off the buffer; the payload of a close, to be echoed.
fn take(state: &mut State) -> Option<Option<Vec<u8>>> {
    if !state.upgraded {
        let end = state.buffer.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
        let head: String = state.buffer.drain(..end).map(char::from).collect();
        state.upgraded = head.starts_with("HTTP/1.1 101");
        state.got.push(format!("head:{}", mask_date(&head)));
        return Some(None);
    }
    let buffer = &state.buffer;
    if buffer.len() < 2 {
        return None;
    }
    let opcode = buffer[0] & 0x0f;
    let mut length = usize::from(buffer[1] & 0x7f);
    let mut at = 2;
    if length == 126 {
        length = usize::from(u16::from_be_bytes(buffer.get(2..4)?.try_into().unwrap()));
        at = 4;
    } else if length == 127 {
        length = u64::from_be_bytes(buffer.get(2..10)?.try_into().unwrap()) as usize;
        at = 10;
    }
    if buffer.len() < at + length {
        return None;
    }
    let payload: Vec<u8> = state.buffer.drain(..at + length).skip(at).collect();
    match opcode {
        1 => {
            let text = String::from_utf8_lossy(&payload).into_owned();
            let text = mask_number(text, "\"timestamp\":", "\"T\"", true);
            let text = mask_number(text, "\"uptime\":", "\"U\"", false);
            state.got.push(format!("text:{text}"));
        }
        8 => {
            let code = payload
                .get(..2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]).to_string())
                .unwrap_or_default();
            let reason = String::from_utf8_lossy(payload.get(2..).unwrap_or_default());
            state.got.push(format!("close:{code}:{reason}"));
            state.closes = true;
            return Some(Some(payload));
        }
        10 => state.pongs += 1,
        other => {
            let hex: String = payload.iter().map(|b| format!("{b:02x}")).collect();
            state.got.push(format!("op{other}:{hex}"));
        }
    }
    Some(None)
}

/// A text, or its parts: a string, or one and how often.
pub fn text_of(text: &Value) -> String {
    let part = |part: &Value| match part.as_str() {
        Some(text) => text.to_owned(),
        None => {
            let times = part[1].as_u64().unwrap() as usize;
            part[0].as_str().unwrap().repeat(times)
        }
    };
    match text.as_array() {
        Some(parts) => parts.iter().map(part).collect(),
        None => part(text),
    }
}

/// The masked client frames of `[[first byte, text or { hex }], ...]`.
pub fn frames(list: &Value) -> Vec<u8> {
    let one = |f: &Value| {
        let first = f[0].as_u64().unwrap() as u8;
        match f[1].get("hex") {
            Some(hex) => frame(first, &unhex(hex.as_str().unwrap())),
            None => frame(first, text_of(&f[1]).as_bytes()),
        }
    };
    list.as_array()
        .into_iter()
        .flatten()
        .flat_map(one)
        .collect()
}

pub fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

/// Several writes on one connection, a pause after each: what came back, and whether it ended.
pub async fn talk(port: u16, parts: &Value) -> Value {
    let socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket.set_nonblocking(true).unwrap();
    let mut reader = tokio::net::TcpStream::from_std(socket.try_clone().unwrap()).unwrap();
    let got: Rc<RefCell<(Vec<u8>, bool)>> = Rc::default();
    let into = got.clone();
    let reading = sb_rt::start(async move {
        let mut chunk = [0_u8; 65_536];
        while let Ok(n @ 1..) = reader.read(&mut chunk).await {
            into.borrow_mut().0.extend_from_slice(&chunk[..n]);
        }
        into.borrow_mut().1 = true;
    });
    for part in parts.as_array().unwrap() {
        let part = part.as_str().unwrap().replace("{port}", &port.to_string());
        // A part that ends in `FIN` is the last the client sends.
        let sent = part.strip_suffix("FIN").unwrap_or(&part);
        let _ = (&socket).write_all(sent.as_bytes());
        if sent != part {
            let _ = socket.shutdown(Shutdown::Write);
        }
        sb_rt::sleep(80.0).await;
    }
    for _ in 0..25 {
        if got.borrow().1 {
            break;
        }
        sb_rt::sleep(10.0).await;
    }
    let (bytes, ended) = got.borrow().clone();
    let _ = socket.shutdown(Shutdown::Both);
    reading.await;
    json!({ "text": mask_date(&String::from_utf8_lossy(&bytes)), "ended": ended })
}

/// One plain request on its own connection, read to the end of the connection.
pub async fn exchange(port: u16, request: &str) -> String {
    let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
    socket
        .write_all(request.replace("{port}", &port.to_string()).as_bytes())
        .unwrap();
    socket.set_nonblocking(true).unwrap();
    let mut got = Vec::new();
    let mut chunk = [0_u8; 65_536];
    let started = std::time::Instant::now();
    loop {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "{request}"
        );
        match socket.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => got.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock => sb_rt::sleep(1.0).await,
            Err(_) => break,
        }
    }
    mask_date(&String::from_utf8_lossy(&got))
}
