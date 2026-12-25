//! `memory/unified/hnsw-write-mutex.ts`: one write to the HNSW index at a time, first come
//! first served. Reads do not come here.

use std::cell::RefCell;
use std::future::Future;

use crate::{Task, start};

pub struct HnswWriteMutex {
    /// What the last one in line settles when it is done.
    queue: RefCell<Task<()>>,
}

impl Default for HnswWriteMutex {
    fn default() -> Self {
        let queue = Task::pending();
        queue.settle(());
        HnswWriteMutex {
            queue: RefCell::new(queue),
        }
    }
}

impl HnswWriteMutex {
    pub fn new() -> Self {
        Self::default()
    }

    /// `await mutex.withLock(fn)` is `start(..).await`. A failure of `fn` reaches this caller
    /// only; the queue goes on.
    pub async fn with_lock<T, F>(&self, run: impl FnOnce() -> F) -> T
    where
        T: Clone + 'static,
        F: Future<Output = T> + 'static,
    {
        let next: Task<()> = Task::pending();
        let previous = self.queue.replace(next.clone());
        previous.await;
        let _release = Release(next);
        start(run()).await
    }
}

struct Release(Task<()>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.settle(());
    }
}
