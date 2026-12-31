//! The process's own stdout and stderr when a child made them stop blocking.
//!
//! A Node child that is given one of them turns blocking off for everyone who holds it, and
//! leaves it so when it is killed. A full pipe then refuses a write instead of waiting, and the
//! rest of the line is lost, which never happens to the original: libuv keeps it and tries again.

use std::io::{self, Write};

/// Writes to `T` and waits for room where the write would block.
pub struct Patient<T>(pub T);

#[cfg(unix)]
impl<T: Write + std::os::fd::AsFd> Write for Patient<T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        loop {
            match self.0.write(bytes) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait_for_room(&self.0),
                done => return done,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        loop {
            match self.0.flush() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait_for_room(&self.0),
                done => return done,
            }
        }
    }
}

#[cfg(unix)]
fn wait_for_room(stream: &impl std::os::fd::AsFd) {
    use std::os::fd::AsRawFd;
    let mut wanted = libc::pollfd {
        fd: stream.as_fd().as_raw_fd(),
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

#[cfg(not(unix))]
impl<T: Write> Write for Patient<T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// `console.log(line)`: a stream that is gone takes nothing, and ends nothing.
pub fn console_log(line: &str) {
    put(&mut io::stdout(), line);
}

/// `console.error(line)`.
pub fn console_error(line: &str) {
    put(&mut io::stderr(), line);
}

fn put<T>(out: &mut T, line: &str)
where
    for<'a> Patient<&'a mut T>: Write,
{
    // One write: lines of several threads do not mix.
    let _ = Patient(out).write_all(format!("{line}\n").as_bytes());
}
