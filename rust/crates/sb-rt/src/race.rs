use crate::task::Task;

/// The winner of a [`race`]; the losers keep running and are the caller's to track.
#[derive(Clone)]
pub struct Won<T> {
    pub index: usize,
    pub value: T,
    pub losers: Vec<Task<T>>,
}

/// `Promise.race`: the first to settle, or the first in the list among those already settled.
/// It is a promise of its own, made and subscribed by this call: it settles one tick after the
/// winner, whether or not anyone awaits it yet.
///
/// # Panics
/// On an empty list, which in JavaScript never settles and here is a mistake.
pub fn race<T: Clone + 'static>(tasks: Vec<Task<T>>) -> Task<Won<T>> {
    assert!(!tasks.is_empty(), "sb_rt::race of nothing");
    let result: Task<Won<T>> = Task::pending();
    for (index, task) in tasks.iter().enumerate() {
        let mut others = tasks.clone();
        others.remove(index);
        let result = result.clone();
        task.then(move |value| {
            result.settle(Won {
                index,
                value: value.clone(),
                losers: others,
            });
        });
    }
    result
}
