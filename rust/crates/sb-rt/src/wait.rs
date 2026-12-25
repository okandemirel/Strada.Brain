//! One `await` of something the kernel settles: a promise, a tick, an immediate, a timer.
//!
//! It is over when its own entry of a queue is reached, not when its task happens to be polled:
//! a wake left behind by a wait that was given up can then neither end it early nor take its
//! place in the queue.

use std::cell::{Cell, RefCell};
use std::future::poll_fn;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::exec::{Exec, Job, current, yield_outside_run};

/// Who goes on when the wait is over.
pub(crate) enum Target {
    /// A task of the kernel, polled on the spot.
    Task(u64),
    /// A library's task, or a combinator with a waker of its own.
    Other(Waker),
}

impl Target {
    fn of(cx: &Context<'_>) -> Target {
        match current().and_then(|exec| exec.running(cx.waker())) {
            Some(task) => Target::Task(task),
            None => Target::Other(cx.waker().clone()),
        }
    }
}

#[derive(Default)]
struct State {
    done: Cell<bool>,
    target: RefCell<Option<Target>>,
    /// The timer of this wait does not count as pending work.
    unref: Cell<bool>,
}

#[derive(Clone, Default)]
pub(crate) struct Wait(Rc<State>);

impl Wait {
    pub(crate) fn done(&self) -> bool {
        self.0.done.get()
    }

    pub(crate) fn poll(&self, cx: &Context<'_>) -> Poll<()> {
        if self.done() {
            return Poll::Ready(());
        }
        let target = Target::of(cx);
        let old = self.0.target.replace(Some(target));
        drop(old);
        Poll::Pending
    }

    pub(crate) fn unref(&self) {
        self.0.unref.set(true);
    }

    pub(crate) fn is_unref(&self) -> bool {
        self.0.unref.get()
    }

    /// Ends the wait, and says who goes on.
    pub(crate) fn finish(&self) -> Option<Target> {
        self.0.done.set(true);
        self.0.target.take()
    }

    /// The future was dropped: nobody goes on.
    pub(crate) fn abandon(&self) {
        let target = self.0.target.take();
        drop(target);
    }

    /// The job that ends this wait, for a queue.
    pub(crate) fn job(&self) -> Job {
        let wait = self.clone();
        Box::new(move |exec| exec.reach(&wait))
    }
}

/// The future's end of a [`Wait`].
#[derive(Default)]
pub(crate) struct Waiting(pub(crate) Wait);

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.abandon();
    }
}

async fn queued(queue: fn(&Exec, Job)) {
    let waiting = Waiting::default();
    match current() {
        Some(exec) => queue(&exec, waiting.0.job()),
        None => return yield_outside_run().await,
    }
    poll_fn(|cx| waiting.0.poll(cx)).await;
}

/// One microtask: `await Promise.resolve()`.
pub async fn yield_now() {
    queued(Exec::microtask).await;
}

/// `process.nextTick`: before the microtasks for code the loop called, after them for code that
/// runs as one.
pub async fn next_tick() {
    queued(Exec::next_tick).await;
}

/// `setImmediate`: after the timers that are due and what already waits from outside.
pub async fn set_immediate() {
    queued(Exec::immediate).await;
}
