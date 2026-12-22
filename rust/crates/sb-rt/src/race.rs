use std::future::Future;

use crate::exec::yield_now;
use crate::task::Task;

/// The winner of a [`race`]; the losers keep running and are the caller's to track.
pub struct Won<T> {
    pub index: usize,
    pub value: T,
    pub losers: Vec<Task<T>>,
}

/// `Promise.race`: the first to settle, or the first in the list among those already settled.
/// The reactions are registered at this call, not at the first await.
///
/// # Panics
/// On an empty list, which in JavaScript never settles and here is a mistake.
pub fn race<T: Clone + 'static>(mut tasks: Vec<Task<T>>) -> impl Future<Output = Won<T>> {
    assert!(!tasks.is_empty(), "sb_rt::race of nothing");
    let first: Task<(usize, T)> = Task::pending();
    for (index, task) in tasks.iter().enumerate() {
        let first = first.clone();
        task.react(move |value| first.settle((index, value.clone())));
    }
    async move {
        let (index, value) = first.await;
        // The race is a promise of its own: it settles one tick after the winner.
        yield_now().await;
        tasks.remove(index);
        Won {
            index,
            value,
            losers: tasks,
        }
    }
}
