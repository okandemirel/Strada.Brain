//! The queues a woken task stands in, which any thread may push to.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Wake, Waker};

pub(crate) const IDLE: u8 = 0;
/// Woken from outside: a socket, another thread, a task a library spawned on tokio.
pub(crate) const OUTSIDE: u8 = 1;
/// Woken by a task being polled.
pub(crate) const MICRO: u8 = 2;

thread_local! {
    /// Set while code of the spine runs as a task or a job: what wakes then is a microtask.
    static IN_TASK: Cell<bool> = const { Cell::new(false) };
    /// Set while the driver runs. What is queued or armed outside it has to wake it.
    static IN_DRIVER: Cell<bool> = const { Cell::new(false) };
}

/// Puts the flag back on a panic too: a later `run` on this thread starts clean.
pub(crate) fn as_microtask<R>(run: impl FnOnce() -> R) -> R {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            IN_TASK.set(self.0);
        }
    }
    let _back = Back(IN_TASK.replace(true));
    run()
}

pub(crate) struct Driving;

impl Driving {
    pub(crate) fn enter() -> Driving {
        IN_DRIVER.set(true);
        Driving
    }
}

/// On a panic too.
impl Drop for Driving {
    fn drop(&mut self) {
        IN_DRIVER.set(false);
    }
}

#[derive(Default)]
pub(crate) struct Queues {
    pub(crate) micro: VecDeque<u64>,
    pub(crate) outside: VecDeque<u64>,
    pub(crate) driver: Option<Waker>,
}

/// The part a waker needs, which may be on another thread.
#[derive(Default)]
pub(crate) struct Shared(Mutex<Queues>);

impl Shared {
    pub(crate) fn queues(&self) -> MutexGuard<'_, Queues> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// For something queued or armed while the driver may be asleep: by a library's task, or
    /// from another thread.
    pub(crate) fn wake_driver(&self) {
        if IN_DRIVER.get() {
            return;
        }
        let driver = self.queues().driver.clone();
        if let Some(driver) = driver {
            driver.wake();
        }
    }
}

pub(crate) struct TaskWaker {
    pub(crate) id: u64,
    /// The queue the task stands in, so that it stands in one only.
    pub(crate) queued: AtomicU8,
    pub(crate) shared: Arc<Shared>,
}

impl Wake for TaskWaker {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let inside = IN_TASK.get();
        let kind = if inside { MICRO } else { OUTSIDE };
        // A microtask wake moves a task that waits outside forward; the entry it leaves behind
        // no longer matches and is skipped.
        if self.queued.fetch_max(kind, Ordering::AcqRel) >= kind {
            return;
        }
        {
            let mut queues = self.shared.queues();
            let queue = if inside {
                &mut queues.micro
            } else {
                &mut queues.outside
            };
            queue.push_back(self.id);
        }
        self.shared.wake_driver();
    }
}
