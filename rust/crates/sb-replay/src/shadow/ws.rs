//! A WebSocket client for a driven daemon's channel on loopback: text frames, blocking.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

pub struct WebSocket {
    stream: TcpStream,
    /// Read and not yet taken as a frame.
    pending: Vec<u8>,
}

/// One frame of the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    Text(String),
    Binary(Vec<u8>),
    /// The status code and reason, where the server gave them.
    Close(Vec<u8>),
}

impl WebSocket {
    /// `GET <path>` with an upgrade, from a page of the same origin.
    pub fn connect(port: u16, path: &str) -> io::Result<WebSocket> {
        let mut stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.write_all(
            format!(
                "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n\
                 Upgrade: websocket\r\nConnection: Upgrade\r\n\
                 Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
                 Sec-WebSocket-Version: 13\r\n\r\n"
            )
            .as_bytes(),
        )?;
        stream.set_read_timeout(Some(Duration::from_millis(100)))?;
        let mut socket = WebSocket {
            stream,
            pending: Vec::new(),
        };
        let started = Instant::now();
        loop {
            if let Some(end) = socket.pending.windows(4).position(|w| w == b"\r\n\r\n") {
                let head: Vec<u8> = socket.pending.drain(..end + 4).collect();
                if !head.starts_with(b"HTTP/1.1 101") {
                    return Err(io::Error::other(format!(
                        "no upgrade: {}",
                        String::from_utf8_lossy(&head)
                    )));
                }
                return Ok(socket);
            }
            if started.elapsed() > super::PATIENCE || !socket.fill()? {
                return Err(io::Error::other("no answer to the upgrade"));
            }
        }
    }

    /// More bytes, if any came within the read timeout; false at the end of the stream.
    fn fill(&mut self) -> io::Result<bool> {
        let mut piece = [0u8; 4096];
        match self.stream.read(&mut piece) {
            Ok(0) => Ok(false),
            Ok(n) => {
                self.pending.extend(piece.iter().take(n));
                Ok(true)
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        // A child that ended: the read is tried again by the caller.
                        | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(true)
            }
            Err(e) => Err(e),
        }
    }

    fn send(&mut self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        let mut frame = vec![0x80 | opcode];
        let length = payload.len();
        match length {
            0..=125 => frame.push(0x80 | length as u8),
            126..=0xffff => {
                frame.push(0x80 | 126);
                frame.extend((length as u16).to_be_bytes());
            }
            _ => {
                frame.push(0x80 | 127);
                frame.extend((length as u64).to_be_bytes());
            }
        }
        // A mask of zeros leaves the payload as it is.
        frame.extend([0u8; 4]);
        frame.extend_from_slice(payload);
        self.stream.write_all(&frame)
    }

    pub fn send_text(&mut self, text: &str) -> io::Result<()> {
        self.send(1, text.as_bytes())
    }

    /// The first whole frame of `pending`.
    fn take(&mut self) -> Option<(u8, Vec<u8>)> {
        let first = *self.pending.first()?;
        let second = *self.pending.get(1)?;
        let (mut at, mut length) = (2usize, usize::from(second & 0x7f));
        let wide = match length {
            126 => 2,
            127 => 8,
            _ => 0,
        };
        if wide > 0 {
            length = self
                .pending
                .get(at..at + wide)?
                .iter()
                .fold(0, |n, b| (n << 8) | usize::from(*b));
            at += wide;
        }
        let end = at.checked_add(length)?;
        let payload = self.pending.get(at..end)?.to_vec();
        self.pending.drain(..end);
        Some((first & 0x0f, payload))
    }

    /// The next frame that arrives within `wait`; a ping is answered and passed over. `None`
    /// when nothing came, and an error when the stream ended.
    pub fn next(&mut self, wait: Duration) -> io::Result<Option<Frame>> {
        let started = Instant::now();
        loop {
            while let Some((opcode, payload)) = self.take() {
                match opcode {
                    1 => {
                        return Ok(Some(Frame::Text(
                            String::from_utf8_lossy(&payload).into_owned(),
                        )));
                    }
                    2 => return Ok(Some(Frame::Binary(payload))),
                    8 => return Ok(Some(Frame::Close(payload))),
                    9 => self.send(10, &payload)?,
                    _ => {}
                }
            }
            if started.elapsed() > wait {
                return Ok(None);
            }
            if !self.fill()? {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the socket ended",
                ));
            }
        }
    }
}
