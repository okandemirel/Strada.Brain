//! The pipe to the helper. A member the original calls without `await` is a blocking round trip
//! ([`Helper::call`]), so it stays one step; an `async` member is a task ([`Helper::call_async`]).
//! Frames are handled in the order they arrive, so what a module says during a call (an event, a
//! log line) is handled before the call returns.
//!
//! When the helper is lost, what was in flight fails as "could not run", and a new one is started
//! after a delay that doubles.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::rc::{Rc, Weak};

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::{Task, Thrown, TimerHandle, date_now, detach, set_timeout};
use tokio::io::Interest;

use super::frame::{Decoder, encode};
use crate::core::strada_mcp_tool_loader::McpThrown;

/// What a call that the helper could not carry out fails with.
pub const LOST_MESSAGE: &str = "could not run: the Node helper process was lost";

const FIRST_DELAY_MS: f64 = 500.0;
const MAX_DELAY_MS: f64 = 30_000.0;
/// A helper that lived this long is not part of a crash loop.
const STABLE_MS: f64 = 60_000.0;

/// How to start the helper.
#[derive(Clone, Debug)]
pub struct HelperSpec {
    /// The `node` to run.
    pub node: String,
    /// `nodehost/host.mjs`.
    pub script: String,
    /// The working directory; this process's when `None`.
    pub cwd: Option<String>,
}

type Reply = Result<Value, McpThrown>;
type Listener = Rc<dyn Fn(&Object)>;

struct Connection {
    stream: Rc<UnixStream>,
    child: Child,
    generation: u64,
    started_at: f64,
}

struct Inner {
    spec: HelperSpec,
    connection: RefCell<Option<Connection>>,
    decoder: RefCell<Decoder>,
    next_id: Cell<u64>,
    generation: Cell<u64>,
    pending: RefCell<HashMap<u64, Task<Reply>>>,
    /// Ids a blocking call waits for, and the answers that have come for them.
    waiting: RefCell<HashMap<u64, Option<Reply>>>,
    listeners: RefCell<HashMap<(String, u64), Listener>>,
    /// The calls that rebuild what a new helper must hold, in order. A keyed one replaces the
    /// earlier one of its key, where it stands.
    setup: RefCell<Vec<(Option<String>, String, Value)>>,
    delay: Cell<f64>,
    restart: RefCell<Option<TimerHandle>>,
    stopped: Cell<bool>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(mut connection) = self.connection.get_mut().take() {
            let _ = connection.stream.shutdown(std::net::Shutdown::Both);
            let _ = connection.child.kill();
            let _ = connection.child.wait();
        }
    }
}

#[derive(Clone)]
pub struct Helper(Rc<Inner>);

fn lost() -> McpThrown {
    McpThrown::new(LOST_MESSAGE)
}

#[allow(unsafe_code)]
fn spawn(spec: &HelperSpec) -> io::Result<(UnixStream, Child)> {
    let (ours, theirs) = UnixStream::pair()?;
    let raw = theirs.as_raw_fd();
    let mut command = Command::new(&spec.node);
    command
        .arg(&spec.script)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    if let Some(cwd) = &spec.cwd {
        command.current_dir(cwd);
    }
    // SAFETY: only async-signal-safe calls between fork and exec, on descriptors that are open.
    unsafe {
        command.pre_exec(move || {
            // `dup2` onto itself would leave close-on-exec set.
            let done = if raw == 3 {
                libc::fcntl(3, libc::F_SETFD, 0)
            } else {
                libc::dup2(raw, 3)
            };
            if done < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn()?;
    drop(theirs);
    Ok((ours, child))
}

impl Helper {
    pub fn new(spec: HelperSpec) -> Self {
        Helper(Rc::new(Inner {
            spec,
            connection: RefCell::default(),
            decoder: RefCell::default(),
            next_id: Cell::new(1),
            generation: Cell::new(0),
            pending: RefCell::default(),
            waiting: RefCell::default(),
            listeners: RefCell::default(),
            setup: RefCell::default(),
            delay: Cell::new(FIRST_DELAY_MS),
            restart: RefCell::default(),
            stopped: Cell::new(false),
        }))
    }

    /// The pid of the running helper.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn pid(&self) -> Option<u32> {
        self.0.connection.borrow().as_ref().map(|c| c.child.id())
    }

    pub fn stop(&self) {
        self.0.stopped.set(true);
        if let Some(timer) = self.0.restart.borrow_mut().take() {
            timer.clear();
        }
        self.disconnect();
    }

    fn disconnect(&self) -> Option<f64> {
        let connection = self.0.connection.borrow_mut().take();
        let mut connection = connection?;
        let _ = connection.stream.shutdown(std::net::Shutdown::Both);
        let _ = connection.child.kill();
        let _ = connection.child.wait();
        Some(connection.started_at)
    }

    /// Starts the helper if none runs and none is waiting for its delay.
    fn ensure(&self) -> Result<(), McpThrown> {
        if self.0.connection.borrow().is_some() {
            return Ok(());
        }
        if self.0.stopped.get() || self.0.restart.borrow().is_some() {
            return Err(lost());
        }
        self.connect().map_err(|e| {
            McpThrown::new(format!("could not run: the Node helper did not start: {e}").as_str())
        })
    }

    fn connect(&self) -> io::Result<()> {
        let (stream, child) = spawn(&self.0.spec)?;
        stream.set_nonblocking(true)?;
        let watched = tokio::net::UnixStream::from_std(stream.try_clone()?)?;
        let stream = Rc::new(stream);
        let generation = self.0.generation.get() + 1;
        self.0.generation.set(generation);
        *self.0.decoder.borrow_mut() = Decoder::default();
        *self.0.connection.borrow_mut() = Some(Connection {
            stream: stream.clone(),
            child,
            generation,
            started_at: date_now(),
        });
        let inner = Rc::downgrade(&self.0);
        detach("node-helper-pipe", async move {
            pump(inner, watched, stream, generation).await;
            Ok::<(), Thrown>(())
        });
        Ok(())
    }

    /// The connection is gone: everything in flight could not run, and a new helper is started
    /// after the delay.
    fn lose(&self, generation: u64) {
        if self
            .0
            .connection
            .borrow()
            .as_ref()
            .is_none_or(|c| c.generation != generation)
        {
            return;
        }
        let started_at = self.disconnect().unwrap_or_default();
        for reply in self.0.waiting.borrow_mut().values_mut() {
            reply.get_or_insert_with(|| Err(lost()));
        }
        let pending = std::mem::take(&mut *self.0.pending.borrow_mut());
        let mut pending: Vec<_> = pending.into_iter().collect();
        pending.sort_by_key(|(id, _)| *id);
        for (_, task) in pending {
            task.settle(Err(lost()));
        }
        if self.0.stopped.get() {
            return;
        }
        if date_now() - started_at >= STABLE_MS {
            self.0.delay.set(FIRST_DELAY_MS);
        }
        let delay = self.0.delay.get();
        self.0.delay.set((delay * 2.0).min(MAX_DELAY_MS));
        let weak = Rc::downgrade(&self.0);
        let timer = set_timeout(delay, move || {
            if let Some(inner) = weak.upgrade() {
                Helper(inner).restart();
            }
        });
        timer.unref();
        *self.0.restart.borrow_mut() = Some(timer);
    }

    fn restart(&self) {
        self.0.restart.borrow_mut().take();
        if self.0.stopped.get() || self.connect().is_err() {
            return;
        }
        let setup = self.0.setup.borrow().clone();
        for (_, op, args) in setup {
            if self.request(&op, args).is_err() {
                return;
            }
        }
    }

    fn write(&self, frame: &Value) -> Result<u64, McpThrown> {
        let Some(bytes) = encode(frame) else {
            return Err(McpThrown::new(
                "could not run: the call does not fit in a frame",
            ));
        };
        let (stream, generation) = match self.0.connection.borrow().as_ref() {
            Some(c) => (c.stream.clone(), c.generation),
            None => return Err(lost()),
        };
        let written = stream
            .set_nonblocking(false)
            .and_then(|()| (&*stream).write_all(&bytes));
        let _ = stream.set_nonblocking(true);
        if written.is_err() {
            self.lose(generation);
            return Err(lost());
        }
        Ok(generation)
    }

    fn frame(&self, op: &str, args: Value) -> (u64, Value) {
        let id = self.0.next_id.get();
        self.0.next_id.set(id + 1);
        let mut frame = Object::new();
        frame.insert("id", id as f64);
        frame.insert("op", op);
        frame.insert("args", args);
        (id, Value::from(frame))
    }

    /// Sends a message that has no answer.
    pub(super) fn notify(&self, op: &str, args: Value) {
        let mut frame = Object::new();
        frame.insert("op", op);
        frame.insert("args", args);
        let _ = self.write(&Value::from(frame));
    }

    /// A round trip that blocks the spine, as the synchronous call it stands for does.
    fn request(&self, op: &str, args: Value) -> Reply {
        let (id, frame) = self.frame(op, args);
        self.0.waiting.borrow_mut().insert(id, None);
        let sent = self.write(&frame);
        let reply = sent.and_then(|generation| self.wait_for(id, generation));
        self.0.waiting.borrow_mut().remove(&id);
        reply
    }

    fn wait_for(&self, id: u64, generation: u64) -> Reply {
        loop {
            let answered = self.0.waiting.borrow().get(&id).cloned().flatten();
            if let Some(reply) = answered {
                // What came in the same read has nothing else to wake it.
                while self.dispatch_one(generation) {}
                return reply;
            }
            if self.dispatch_one(generation) {
                continue;
            }
            let stream = match self.0.connection.borrow().as_ref() {
                Some(c) if c.generation == generation => c.stream.clone(),
                _ => return Err(lost()),
            };
            let mut buffer = [0_u8; 65536];
            let read = stream
                .set_nonblocking(false)
                .and_then(|()| (&*stream).read(&mut buffer));
            let _ = stream.set_nonblocking(true);
            match read {
                Ok(0) => self.lose(generation),
                Ok(n) => self
                    .0
                    .decoder
                    .borrow_mut()
                    .push(buffer.get(..n).unwrap_or_default()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => self.lose(generation),
            }
        }
    }

    pub(super) fn call(&self, op: &str, args: Value) -> Reply {
        self.ensure()?;
        self.request(op, args)
    }

    /// A call that also has to be made to every helper started later.
    pub(super) fn call_setup(&self, key: Option<&str>, op: &str, args: Value) -> Reply {
        let reply = self.call(op, args.clone());
        if reply.is_ok() {
            self.remember(key, op, args);
        }
        reply
    }

    pub(super) fn remember(&self, key: Option<&str>, op: &str, args: Value) {
        let mut setup = self.0.setup.borrow_mut();
        let entry = (key.map(str::to_owned), op.to_owned(), args);
        match setup
            .iter_mut()
            .find(|(k, _, _)| key.is_some() && k.as_deref() == key)
        {
            Some(slot) => *slot = entry,
            None => setup.push(entry),
        }
    }

    /// Sends now, as a call to an `async` function starts at the call.
    pub(super) fn call_async(&self, op: &str, args: Value) -> Task<Reply> {
        let task: Task<Reply> = Task::pending();
        if let Err(error) = self.ensure() {
            task.settle(Err(error));
            return task;
        }
        let (id, frame) = self.frame(op, args);
        self.0.pending.borrow_mut().insert(id, task.clone());
        if let Err(error) = self.write(&frame) {
            self.0.pending.borrow_mut().remove(&id);
            if !task.is_settled() {
                task.settle(Err(error));
            }
        }
        task
    }

    /// The id the next request will carry.
    pub(super) fn next_id(&self) -> u64 {
        self.0.next_id.get()
    }

    pub(super) fn listen(&self, event: &str, handle: u64, listener: Listener) {
        self.0
            .listeners
            .borrow_mut()
            .insert((event.to_owned(), handle), listener);
    }

    /// Handles one buffered frame; `false` when there is none.
    fn dispatch_one(&self, generation: u64) -> bool {
        let next = self.0.decoder.borrow_mut().next();
        let frame = match next {
            Ok(Some(ref value)) if let Value::Object(frame) = value => frame.clone(),
            Ok(None) => return false,
            _ => {
                self.lose(generation);
                return false;
            }
        };
        if let Some(id) = frame.get("reply").and_then(Value::as_number) {
            let id = id as u64;
            let reply = match frame.get("error") {
                Some(Value::Object(error)) => Err(McpThrown {
                    message: error
                        .get("message")
                        .and_then(Value::as_str)
                        .cloned()
                        .unwrap_or_else(JsString::new),
                    issues: error.get("issues").cloned(),
                }),
                _ => Ok(frame.get("ok").cloned().unwrap_or(Value::Undefined)),
            };
            if let Some(slot) = self.0.waiting.borrow_mut().get_mut(&id) {
                *slot = Some(reply);
                return true;
            }
            let task = self.0.pending.borrow_mut().remove(&id);
            if let Some(task) = task {
                task.settle(reply);
            }
        } else if let Some(event) = frame.get("event").and_then(Value::as_str) {
            let event = event.to_string_lossy();
            if event == "log" {
                super::strada::log(&frame);
                return true;
            }
            let handle = frame
                .get("handle")
                .and_then(Value::as_number)
                .unwrap_or_default() as u64;
            let listener = self.0.listeners.borrow().get(&(event, handle)).cloned();
            if let Some(listener) = listener {
                listener(&frame);
            }
        }
        true
    }
}

/// Reads what arrives while nothing blocks on the pipe.
async fn pump(
    inner: Weak<Inner>,
    watched: tokio::net::UnixStream,
    stream: Rc<UnixStream>,
    generation: u64,
) {
    loop {
        if watched.readable().await.is_err() {
            break;
        }
        let Some(helper) = inner.upgrade().map(Helper) else {
            return;
        };
        if helper.0.generation.get() != generation || helper.0.connection.borrow().is_none() {
            return;
        }
        let mut buffer = [0_u8; 65536];
        match watched.try_io(Interest::READABLE, || (&*stream).read(&mut buffer)) {
            Ok(0) => break,
            Ok(n) => {
                helper
                    .0
                    .decoder
                    .borrow_mut()
                    .push(buffer.get(..n).unwrap_or_default());
                while helper.dispatch_one(generation) {}
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(_) => break,
        }
    }
    if let Some(helper) = inner.upgrade().map(Helper) {
        helper.lose(generation);
    }
}
