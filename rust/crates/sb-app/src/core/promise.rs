//! A promise that is settled from the start.

use sb_rt::Task;

pub(crate) fn resolved<T: Clone + 'static>(value: T) -> Task<T> {
    let task = Task::pending();
    task.settle(value);
    task
}
