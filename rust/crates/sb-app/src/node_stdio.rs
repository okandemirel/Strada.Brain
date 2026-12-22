//! `process.stdout` and `process.stderr`, as far as a command that writes and ends needs them.
//!
//! A file or a device is written on the spot with one call. A pipe, a socket or a terminal
//! never makes the writer wait: what has no room is kept, and `flush` writes it, which is what
//! a Node process does before it ends by itself. Errors are worded as Node words them.

use std::fs::File;
use std::io::{self, IsTerminal, Write};
use std::os::fd::BorrowedFd;

use sb_log::node_fs;

pub struct NodeStdio {
    /// A descriptor of its own: `std`'s handles swallow `EBADF` and keep a buffer.
    stream: Option<File>,
    on_the_spot: bool,
    queued: Vec<u8>,
}

impl NodeStdio {
    pub fn new(fd: BorrowedFd<'_>) -> Self {
        let stream = fd.try_clone_to_owned().ok().map(File::from);
        let on_the_spot = stream.as_ref().is_some_and(|file| {
            use std::os::unix::fs::FileTypeExt;
            file.metadata().is_ok_and(|m| {
                m.is_file() || (m.file_type().is_char_device() && !file.is_terminal())
            })
        });
        Self {
            stream,
            on_the_spot,
            queued: Vec::new(),
        }
    }

    /// Writes as much of the queue as there is room for now.
    fn push(&mut self) -> io::Result<()> {
        let Some(stream) = self.stream.as_mut() else {
            self.queued.clear();
            return Ok(());
        };
        while !self.queued.is_empty() {
            match stream.write(&self.queued) {
                Ok(written) => {
                    self.queued.drain(..written);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    self.queued.clear();
                    let reason = node_fs::reason(&e);
                    let code = reason.split(':').next().unwrap_or_default();
                    return Err(io::Error::other(format!("write {code}")));
                }
            }
        }
        Ok(())
    }

    /// `fs.writeSync`, once: what a short write leaves out is not tried again.
    fn write_once(&mut self, bytes: &[u8]) -> io::Result<()> {
        let Some(stream) = self.stream.as_mut() else {
            return Ok(());
        };
        loop {
            match stream.write(bytes) {
                Ok(_) => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    let why = format!("{}, write", node_fs::reason(&e));
                    return Err(io::Error::other(why));
                }
            }
        }
    }

    fn wait_for_room(&self) {
        use std::os::fd::AsRawFd;
        let Some(stream) = self.stream.as_ref() else {
            return;
        };
        let mut wanted = libc::pollfd {
            fd: stream.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        // SAFETY: one `pollfd`, which `wanted` is, over a descriptor that `stream` keeps open.
        // An interrupted or failed wait only makes the caller try to write again.
        #[allow(unsafe_code)]
        unsafe {
            libc::poll(&raw mut wanted, 1, -1);
        }
    }
}

impl Write for NodeStdio {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.on_the_spot {
            self.write_once(bytes)?;
        } else {
            self.queued.extend_from_slice(bytes);
            self.push()?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        loop {
            self.push()?;
            if self.queued.is_empty() {
                return Ok(());
            }
            self.wait_for_room();
        }
    }
}
