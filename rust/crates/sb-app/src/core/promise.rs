//! A promise that is settled from the start.

use std::cell::RefCell;
use std::rc::Rc;

use sb_rt::{Task, all, start};

pub(crate) fn resolved<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}

/// An async function called and not awaited yet, for an answer that cannot be cloned: it runs
/// to its first await now, and the returned future hands over the answer.
pub(crate) fn started<T: 'static>(
    future: impl Future<Output = T> + 'static,
) -> impl Future<Output = T> + 'static {
    let started = Started::new(future);
    async move {
        started.done.clone().await;
        started.take()
    }
}

/// An async function called, whose answer cannot be cloned.
pub(crate) struct Started<T> {
    done: Task<()>,
    slot: Rc<RefCell<Option<T>>>,
}

impl<T: 'static> Started<T> {
    pub(crate) fn new(future: impl Future<Output = T> + 'static) -> Self {
        let slot: Rc<RefCell<Option<T>>> = Rc::default();
        let filled = slot.clone();
        let done = start(async move {
            let value = future.await;
            *filled.borrow_mut() = Some(value);
        });
        Self { done, slot }
    }

    fn take(&self) -> T {
        let value = self.slot.borrow_mut().take();
        value.expect("the task that fills the slot has finished")
    }
}

/// `await Promise.allSettled([a, b, c])`.
pub(crate) async fn all_settled<A: 'static, B: 'static, C: 'static>(
    a: Started<A>,
    b: Started<B>,
    c: Started<C>,
) -> (A, B, C) {
    all(vec![a.done.clone(), b.done.clone(), c.done.clone()]).await;
    (a.take(), b.take(), c.take())
}
