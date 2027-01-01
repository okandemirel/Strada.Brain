//! The DB thread. Every connection of the process lives on it, so database work happens one
//! block at a time, as it does on Node's only thread, and a call blocks its caller.

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{JoinHandle, ThreadId};

use rusqlite::Connection;

use crate::DbError;
use crate::open::{open_database, open_existing_database};

type Job = Box<dyn FnOnce(&mut Conns) + Send>;

enum Message {
    Run(Job),
    /// Close every connection and end.
    Stop,
}

thread_local! {
    static ON_DB_THREAD: Cell<bool> = const { Cell::new(false) };
}

/// The connections, as a job on the DB thread sees them.
#[derive(Default)]
pub struct Conns {
    open: HashMap<u64, Connection>,
    last: u64,
}

impl Conns {
    fn insert(&mut self, connection: Connection) -> u64 {
        self.last += 1;
        self.open.insert(self.last, connection);
        self.last
    }

    /// The connection of a handle; `None` once it was closed.
    pub fn get(&self, handle: &Handle) -> Option<&Connection> {
        self.open.get(&handle.0.id)
    }
}

/// The way to the DB thread. When the last `Db` is dropped, every connection is closed and the
/// thread has ended when the drop returns, as better-sqlite3 closes its databases when Node
/// runs out of work: the write-ahead log is folded into the file and removed.
/// `std::process::exit` drops nothing and leaves the log, as `process.exit` does.
#[derive(Clone)]
pub struct Db {
    thread: Arc<DbThread>,
}

struct DbThread {
    jobs: mpsc::Sender<Message>,
    id: ThreadId,
    running: Mutex<Option<JoinHandle<()>>>,
    /// Ends when the thread has closed its connections.
    #[cfg(windows)]
    closed: Mutex<mpsc::Receiver<()>>,
}

impl Drop for DbThread {
    fn drop(&mut self) {
        let running = self.running.get_mut();
        let Some(running) = running.unwrap_or_else(PoisonError::into_inner).take() else {
            return;
        };
        // A thread that is gone has closed its connections already.
        let _ = self.jobs.send(Message::Stop);
        // A job that holds the last `Db` cannot wait for its own thread.
        if std::thread::current().id() != self.id {
            #[cfg(not(windows))]
            {
                // Every job catches its own panic, so there is none to take over here.
                let _ = running.join();
            }
            #[cfg(windows)]
            wait_for_close(&running, &self.closed);
        }
    }
}

/// The last `Db` may be a thread local's, dropped while its thread exits: Windows holds the
/// loader lock then, which the database thread needs to end, so a join would never return.
/// What is waited for is the close of the connections; the thread ends by itself after it.
#[cfg(windows)]
#[allow(unsafe_code)]
fn wait_for_close(running: &JoinHandle<()>, closed: &Mutex<mpsc::Receiver<()>>) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    let closed = closed.lock().unwrap_or_else(PoisonError::into_inner);
    let pause = std::time::Duration::from_millis(10);
    while closed.recv_timeout(pause) == Err(mpsc::RecvTimeoutError::Timeout) {
        // At the process's exit the thread is gone without having said anything.
        // SAFETY: the handle is open while `running` lives.
        if unsafe { WaitForSingleObject(running.as_raw_handle(), 0) } == WAIT_OBJECT_0 {
            break;
        }
    }
}

/// One open connection. It closes when the last clone is dropped, or with [`Db::close`].
#[derive(Clone)]
pub struct Handle(Arc<Owned>);

struct Owned {
    id: u64,
    jobs: mpsc::Sender<Message>,
}

impl Drop for Owned {
    fn drop(&mut self) {
        let id = self.id;
        // A thread that is gone has closed its connections already.
        let _ = self
            .jobs
            .send(Message::Run(Box::new(move |conns: &mut Conns| {
                conns.open.remove(&id);
            })));
    }
}

impl fmt::Debug for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "connection {}", self.0.id)
    }
}

fn gone() -> DbError {
    DbError::Error("the database thread is gone".to_owned())
}

/// The error of a call on a closed connection, as better-sqlite3 words it.
fn closed() -> DbError {
    DbError::Type("The database connection is not open".to_owned())
}

impl Db {
    /// Starts the DB thread.
    pub fn spawn() -> Result<Db, DbError> {
        let (jobs, inbox) = mpsc::channel::<Message>();
        #[cfg(windows)]
        let (closing, closed) = mpsc::channel::<()>();
        let running = std::thread::Builder::new()
            .name("sb-db".to_owned())
            .spawn(move || {
                ON_DB_THREAD.set(true);
                let mut conns = Conns::default();
                for message in inbox {
                    match message {
                        Message::Run(job) => job(&mut conns),
                        Message::Stop => break,
                    }
                }
                drop(conns);
                #[cfg(windows)]
                drop(closing);
            })
            .map_err(|e| DbError::Error(format!("the database thread did not start: {e}")))?;
        let thread = DbThread {
            jobs,
            id: running.thread().id(),
            running: Mutex::new(Some(running)),
            #[cfg(windows)]
            closed: Mutex::new(closed),
        };
        Ok(Db {
            thread: Arc::new(thread),
        })
    }

    /// Runs `job` on the DB thread and waits for its answer. Not a yield point. A panic in the
    /// job comes out here and leaves the thread running.
    ///
    /// Panics when a job calls it: the thread would wait for itself.
    pub fn call<R: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Conns) -> Result<R, DbError> + Send + 'static,
    ) -> Result<R, DbError> {
        assert!(
            !ON_DB_THREAD.get(),
            "Db::call from the database thread would wait for itself"
        );
        let (reply, answer) = mpsc::sync_channel(1);
        self.thread
            .jobs
            .send(Message::Run(Box::new(move |conns: &mut Conns| {
                let outcome = catch_unwind(AssertUnwindSafe(|| job(conns)));
                // The caller waits for this, so it is there to receive it.
                let _ = reply.send(outcome);
            })))
            .map_err(|_| gone())?;
        match answer.recv().map_err(|_| gone())? {
            Ok(outcome) => outcome,
            Err(panic) => resume_unwind(panic),
        }
    }

    /// Runs `job` with the connection of `handle`.
    pub fn with<R: Send + 'static>(
        &self,
        handle: &Handle,
        job: impl FnOnce(&Connection) -> Result<R, DbError> + Send + 'static,
    ) -> Result<R, DbError> {
        let id = handle.0.id;
        self.call(move |conns| job(conns.open.get(&id).ok_or_else(closed)?))
    }

    /// `new Database(path)`.
    pub fn open(&self, path: &str) -> Result<Handle, DbError> {
        let path = path.to_owned();
        let id = self.call(move |conns| Ok(conns.insert(open_database(&path)?)))?;
        Ok(Handle(Arc::new(Owned {
            id,
            jobs: self.thread.jobs.clone(),
        })))
    }

    /// `new Database(path, { readonly, fileMustExist: true })`.
    pub fn open_existing(&self, path: &str, readonly: bool) -> Result<Handle, DbError> {
        let path = path.to_owned();
        let id =
            self.call(move |conns| Ok(conns.insert(open_existing_database(&path, readonly)?)))?;
        Ok(Handle(Arc::new(Owned {
            id,
            jobs: self.thread.jobs.clone(),
        })))
    }

    /// `database.close()`: done when it returns. Closing twice does nothing.
    pub fn close(&self, handle: &Handle) -> Result<(), DbError> {
        let id = handle.0.id;
        self.call(move |conns| match conns.open.remove(&id) {
            Some(connection) => connection.close().map_err(|(_, e)| e.into()),
            None => Ok(()),
        })
    }
}
