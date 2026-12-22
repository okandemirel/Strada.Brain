//! The DB thread. Every connection of the process lives on it, so database work happens one
//! block at a time, as it does on Node's only thread, and a call blocks its caller.

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, mpsc};

use rusqlite::Connection;

use crate::DbError;
use crate::open::open_database;

type Job = Box<dyn FnOnce(&mut Conns) + Send>;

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

/// The way to the DB thread. The thread ends when the last `Db` and [`Handle`] are gone.
#[derive(Clone)]
pub struct Db {
    jobs: mpsc::Sender<Job>,
}

/// One open connection. It closes when the last clone is dropped, or with [`Db::close`].
#[derive(Clone)]
pub struct Handle(Arc<Owned>);

struct Owned {
    id: u64,
    jobs: mpsc::Sender<Job>,
}

impl Drop for Owned {
    fn drop(&mut self) {
        let id = self.id;
        // A thread that is gone has closed its connections already.
        let _ = self.jobs.send(Box::new(move |conns: &mut Conns| {
            conns.open.remove(&id);
        }));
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
        let (jobs, inbox) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("sb-db".to_owned())
            .spawn(move || {
                ON_DB_THREAD.set(true);
                let mut conns = Conns::default();
                for job in inbox {
                    job(&mut conns);
                }
            })
            .map_err(|e| DbError::Error(format!("the database thread did not start: {e}")))?;
        Ok(Db { jobs })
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
        self.jobs
            .send(Box::new(move |conns: &mut Conns| {
                let outcome = catch_unwind(AssertUnwindSafe(|| job(conns)));
                // The caller waits for this, so it is there to receive it.
                let _ = reply.send(outcome);
            }))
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
            jobs: self.jobs.clone(),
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
