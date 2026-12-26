//! One accepted socket. A write is handed to the system at once, as libuv does; what the system
//! does not take is queued and drained by a task of the socket.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::io;
use std::net::Shutdown;
use std::rc::Rc;

use sb_rt::{AbortController, AbortReason, AbortSignal, abortable, start};
use tokio::net::TcpStream;
use tokio::sync::Notify;

struct Inner {
    stream: TcpStream,
    /// The same socket, for `shutdown`.
    control: std::net::TcpStream,
    queue: RefCell<VecDeque<u8>>,
    wake: Notify,
    drained: Notify,
    ending: Cell<bool>,
    /// No write will be taken any more: ended, destroyed or failed.
    closed: Cell<bool>,
    destroyed: AbortController,
}

/// Clones are the same socket.
#[derive(Clone)]
pub struct Sock(Rc<Inner>);

impl Sock {
    pub fn new(stream: TcpStream) -> io::Result<Self> {
        // As `net.Server` hands sockets to `http`: small writes do not wait for each other. Its
        // result is not looked at: a socket the peer has reset is still a connection.
        let _ = stream.set_nodelay(true);
        let stream = stream.into_std()?;
        let control = stream.try_clone()?;
        let sock = Self(Rc::new(Inner {
            stream: TcpStream::from_std(stream)?,
            control,
            queue: RefCell::default(),
            wake: Notify::new(),
            drained: Notify::new(),
            ending: Cell::new(false),
            closed: Cell::new(false),
            destroyed: AbortController::new(),
        }));
        let writer = sock.clone();
        drop(start(async move { writer.drain().await }));
        Ok(sock)
    }

    pub fn destroyed(&self) -> &AbortSignal {
        self.0.destroyed.signal()
    }

    pub fn is_destroyed(&self) -> bool {
        self.0.destroyed.signal().aborted()
    }

    /// Takes as much as the system takes now.
    fn push(&self) {
        let mut queue = self.0.queue.borrow_mut();
        while !queue.is_empty() {
            let (front, _) = queue.as_slices();
            match self.0.stream.try_write(front) {
                Ok(written) => drop(queue.drain(..written)),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => {
                    queue.clear();
                    self.0.closed.set(true);
                }
            }
        }
        drop(queue);
        self.0.drained.notify_waiters();
        if self.0.ending.get() {
            let _ = self.0.control.shutdown(Shutdown::Write);
        }
    }

    async fn drain(self) {
        let signal = self.0.destroyed.signal();
        loop {
            if self.0.queue.borrow().is_empty() {
                if self.0.ending.get() || abortable(self.0.wake.notified(), signal).await.is_err() {
                    return;
                }
                continue;
            }
            if abortable(self.0.stream.writable(), signal).await.is_err() {
                return;
            }
            self.push();
        }
    }

    pub fn write(&self, bytes: &[u8]) {
        if self.0.closed.get() || self.0.ending.get() {
            return;
        }
        let was_empty = self.0.queue.borrow().is_empty();
        self.0.queue.borrow_mut().extend(bytes);
        if was_empty {
            self.push();
            self.0.wake.notify_one();
        }
    }

    /// Waits until the queue is with the system.
    pub async fn flushed(&self) {
        while !self.0.queue.borrow().is_empty() && !self.is_destroyed() {
            if abortable(self.0.drained.notified(), self.0.destroyed.signal())
                .await
                .is_err()
            {
                return;
            }
        }
    }

    /// `socket.end()`: nothing after what is queued.
    pub fn end(&self) {
        if self.0.ending.replace(true) {
            return;
        }
        if self.0.queue.borrow().is_empty() {
            let _ = self.0.control.shutdown(Shutdown::Write);
        }
        self.0.wake.notify_one();
    }

    /// `socket.destroy()`.
    pub fn destroy(&self) {
        if self.is_destroyed() {
            return;
        }
        self.0.closed.set(true);
        self.0.queue.borrow_mut().clear();
        let _ = self.0.control.shutdown(Shutdown::Both);
        self.0.destroyed.abort(AbortReason::Aborted);
    }

    /// The bytes that came; `None` at the end of the stream, on an error and once destroyed.
    pub async fn read(&self) -> Option<Vec<u8>> {
        let mut buffer = vec![0_u8; 64 * 1024];
        loop {
            if self.is_destroyed() {
                return None;
            }
            abortable(self.0.stream.readable(), self.0.destroyed.signal())
                .await
                .ok()?
                .ok()?;
            match self.0.stream.try_read(&mut buffer) {
                Ok(0) => return None,
                Ok(read) => {
                    buffer.truncate(read);
                    return Some(buffer);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => return None,
            }
        }
    }
}

#[cfg(test)]
// Test code may unwrap.
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_accepted_socket_does_not_hold_small_writes_back() {
        sb_rt::run(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let _client = TcpStream::connect(address).await.unwrap();
            let (stream, _) = listener.accept().await.unwrap();
            assert!(Sock::new(stream).unwrap().0.stream.nodelay().unwrap());
        })
        .unwrap();
    }
}
