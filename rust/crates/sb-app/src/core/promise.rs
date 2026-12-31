//! A promise that is settled from the start.

use std::cell::RefCell;
use std::rc::Rc;

use sb_rt::{Task, start};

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
    let slot: Rc<RefCell<Option<T>>> = Rc::default();
    let filled = slot.clone();
    let task = start(async move {
        let value = future.await;
        *filled.borrow_mut() = Some(value);
    });
    async move {
        task.await;
        let value = slot.borrow_mut().take();
        value.expect("the task that fills the slot has finished")
    }
}
