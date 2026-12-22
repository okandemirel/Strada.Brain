//! `process.stdout` and `process.stderr`, as far as a command that writes and ends needs them.
//!
//! A file or a device is written on the spot with one call. A pipe or a socket is stopped from
//! blocking, as libuv stops it, so the writer never waits: what has no room is kept, and
//! `flush` writes it, which is what a Node process does before it ends by itself. What is
//! still kept when the process is made to leave is lost. Errors are worded as Node words them.

use std::fs::File;
use std::io::{self, IsTerminal, Write};
use std::os::fd::{AsRawFd, BorrowedFd};
use std::os::unix::fs::FileTypeExt;

use sb_log::node_fs;

pub struct NodeStdio {
    /// A descriptor of its own: `std`'s handles swallow `EBADF` and keep a buffer.
    stream: Option<File>,
    on_the_spot: bool,
    queued: Vec<u8>,
    /// This one stopped the stream from blocking, and lets it block again when it is done: the
    /// setting belongs to whoever else holds the stream too.
    blocked_before: bool,
}

impl NodeStdio {
    pub fn new(fd: BorrowedFd<'_>) -> Self {
        let stream = fd.try_clone_to_owned().ok().map(File::from);
        let (mut on_the_spot, mut blocked_before) = (false, false);
        if let Some(file) = stream.as_ref()
            && let Ok(found) = file.metadata()
        {
            let kind = found.file_type();
            on_the_spot = kind.is_file() || (kind.is_char_device() && !file.is_terminal());
            if kind.is_fifo() || kind.is_socket() {
                blocked_before = set_blocking(file, false);
            }
        }
        Self {
            stream,
            on_the_spot,
            queued: Vec::new(),
            blocked_before,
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

/// Whether the stream was changed. One that cannot be asked or told is left as it is.
fn set_blocking(file: &File, blocking: bool) -> bool {
    let fd = file.as_raw_fd();
    // SAFETY: reads and writes the status flags of a descriptor that `file` keeps open.
    #[allow(unsafe_code)]
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags == -1 || (flags & libc::O_NONBLOCK == 0) == blocking {
            return false;
        }
        libc::fcntl(fd, libc::F_SETFL, flags ^ libc::O_NONBLOCK) != -1
    }
}

impl Drop for NodeStdio {
    fn drop(&mut self) {
        if let Some(stream) = self.stream.as_ref().filter(|_| self.blocked_before) {
            set_blocking(stream, true);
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
