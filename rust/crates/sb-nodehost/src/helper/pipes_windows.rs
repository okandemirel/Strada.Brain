//! The pipe to the helper on Windows, which has no socket pair to inherit: two named pipes, one
//! each way, that `host.mjs` connects to. One thread reads, so that neither a blocking call nor
//! the task that watches the pipe holds up a write.

#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::fs::{File, OpenOptions};
use std::future::poll_fn;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Child;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Poll, Waker};

use windows_sys::Win32::Foundation::{
    ERROR_PIPE_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, PIPE_ACCESS_OUTBOUND,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};

/// The variable `host.mjs` finds the pipes' name in.
const AT: &str = "SB_NODEHOST_PIPE";

fn server(name: &str, access: u32) -> io::Result<File> {
    let wide: Vec<u16> = std::ffi::OsStr::new(name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: the name is null-terminated; no attributes, so nothing is inherited.
    let handle = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            access | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            65536,
            65536,
            0,
            std::ptr::null(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a handle that was just opened and that nothing else holds.
    Ok(File::from(unsafe { OwnedHandle::from_raw_handle(handle) }))
}

/// Waits for the other end to be opened.
fn connect(pipe: &File) -> io::Result<()> {
    // SAFETY: the handle is a pipe's server end, opened without overlapping.
    let connected = unsafe {
        ConnectNamedPipe(pipe.as_raw_handle() as HANDLE, std::ptr::null_mut()) != 0
            || GetLastError() == ERROR_PIPE_CONNECTED
    };
    if connected {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(super) struct Pipe {
    to_node: RefCell<Option<File>>,
    connected: Cell<bool>,
    chunks: Receiver<Vec<u8>>,
    /// What a read did not take of its chunk.
    left: RefCell<Vec<u8>>,
    waker: Arc<Mutex<Option<Waker>>>,
}

fn wake(waker: &Mutex<Option<Waker>>) {
    let waiting = waker.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(waiting) = waiting {
        waiting.wake();
    }
}

/// Starts `command` with the pipes it is to connect to.
pub(super) fn spawn(mut command: std::process::Command) -> io::Result<(Pipe, Child)> {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let name = format!(
        r"\\.\pipe\sb-nodehost-{}-{}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    );
    let (into, out_of) = (format!("{name}-in"), format!("{name}-out"));
    let to_node = server(&into, PIPE_ACCESS_OUTBOUND)?;
    let from_node = server(&out_of, PIPE_ACCESS_INBOUND)?;
    let child = command.env(AT, &name).spawn()?;

    let (send, chunks) = channel();
    let waker = Arc::<Mutex<Option<Waker>>>::default();
    let heard = waker.clone();
    std::thread::Builder::new()
        .name("node-helper-read".to_owned())
        .spawn(move || {
            let mut from_node = from_node;
            if connect(&from_node).is_ok() {
                let mut buffer = vec![0_u8; 65_536];
                loop {
                    let n = match from_node.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    let chunk = buffer.get(..n).unwrap_or_default().to_vec();
                    if send.send(chunk).is_err() {
                        return;
                    }
                    wake(&heard);
                }
            }
            drop(send);
            wake(&heard);
        })?;
    // A helper that ends before it connects would be waited for without end.
    let process = child.as_handle().try_clone_to_owned()?;
    std::thread::Builder::new()
        .name("node-helper-wait".to_owned())
        .spawn(move || {
            // SAFETY: the handle stays open while this thread holds it.
            unsafe { WaitForSingleObject(process.as_raw_handle() as HANDLE, INFINITE) };
            // Opening an end that nobody opened releases the wait; any other refuses.
            drop(OpenOptions::new().read(true).open(&into));
            drop(OpenOptions::new().write(true).open(&out_of));
        })?;
    let pipe = Pipe {
        to_node: RefCell::new(Some(to_node)),
        connected: Cell::new(false),
        chunks,
        left: RefCell::default(),
        waker,
    };
    Ok((pipe, child))
}

impl Pipe {
    pub(super) fn write_all(&self, bytes: &[u8]) -> io::Result<()> {
        let to_node = self.to_node.borrow();
        let Some(to_node) = to_node.as_ref() else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        if !self.connected.get() {
            connect(to_node)?;
            self.connected.set(true);
        }
        (&*to_node).write_all(bytes)
    }

    fn take(&self, chunk: &[u8], into: &mut [u8]) -> usize {
        let n = chunk.len().min(into.len());
        let (now, later) = chunk.split_at(n);
        if let Some(into) = into.get_mut(..n) {
            into.copy_from_slice(now);
        }
        *self.left.borrow_mut() = later.to_vec();
        n
    }

    /// What has arrived; `WouldBlock` when nothing has.
    fn try_read(&self, into: &mut [u8]) -> io::Result<usize> {
        let left = std::mem::take(&mut *self.left.borrow_mut());
        if !left.is_empty() {
            return Ok(self.take(&left, into));
        }
        match self.chunks.try_recv() {
            Ok(chunk) => Ok(self.take(&chunk, into)),
            Err(TryRecvError::Empty) => Err(io::ErrorKind::WouldBlock.into()),
            Err(TryRecvError::Disconnected) => Ok(0),
        }
    }

    /// Blocks until something has arrived; zero at the end.
    pub(super) fn read(&self, into: &mut [u8]) -> io::Result<usize> {
        match self.try_read(into) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(self
                .chunks
                .recv()
                .map_or(0, |chunk| self.take(&chunk, into))),
            other => other,
        }
    }

    /// [`read`](Self::read) for the task that watches: it sleeps and does not block.
    pub(super) async fn heard(&self, into: &mut [u8]) -> io::Result<usize> {
        poll_fn(|cx| {
            // Before the look, so that nothing arrives unnoticed between.
            *self.waker.lock().unwrap_or_else(PoisonError::into_inner) = Some(cx.waker().clone());
            match self.try_read(into) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => Poll::Pending,
                other => Poll::Ready(other),
            }
        })
        .await
    }

    /// Ends the helper's input.
    pub(super) fn shutdown(&self) {
        drop(self.to_node.take());
    }
}
