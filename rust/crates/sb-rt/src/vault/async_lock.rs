//! `vault/async-lock.ts`: a first-come-first-served lock that is not re-entrant, and says so
//! instead of waiting for itself for ever.

use std::cell::{Cell, RefCell};
use std::future::Future;

use crate::{Task, ambient_of, ambient_scope, start};

/// The locks the current chain of calls holds, or held when it was detached.
struct Holding(Vec<u64>);

thread_local! {
    static LAST: Cell<u64> = const { Cell::new(0) };
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "AsyncLock re-entrancy detected: call chain tried to acquire the lock while already \
     holding it — this would deadlock. Refactor the inner call site to use the internal \
     (`*Internal`) helper that assumes the lock is already held."
)]
pub struct Reentrancy;

pub struct AsyncLock {
    id: u64,
    tail: RefCell<Task<()>>,
}

impl Default for AsyncLock {
    fn default() -> Self {
        let id = LAST.get() + 1;
        LAST.set(id);
        let tail = Task::pending();
        tail.settle(());
        AsyncLock {
            id,
            tail: RefCell::new(tail),
        }
    }
}

impl AsyncLock {
    pub fn new() -> Self {
        Self::default()
    }

    /// `await lock.run(fn)` is `start(lock.run(fn)).await`.
    pub async fn run<T, F>(&self, run: impl FnOnce() -> F) -> Result<T, Reentrancy>
    where
        T: Clone + 'static,
        F: Future<Output = T> + 'static,
    {
        let held = ambient_of::<Holding>();
        let held: &[u64] = held.as_ref().map_or(&[], |held| &held.0);
        if held.contains(&self.id) {
            return Err(Reentrancy);
        }
        let mut holding = held.to_vec();
        holding.push(self.id);
        let release: Task<()> = Task::pending();
        let previous = self.tail.replace(release.clone());
        let _release = Release(release);
        previous.await;
        Ok(ambient_scope(Holding(holding), || start(run())).await)
    }
}

struct Release(Task<()>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.settle(());
    }
}
