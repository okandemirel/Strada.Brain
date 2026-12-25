use std::cell::RefCell;
use std::rc::Rc;

use crate::task::Task;

/// `Promise.all` of promises that cannot reject: settles in the reaction of the last one, with
/// the values in the order of the list. An empty list is settled from the start.
pub fn all<T: Clone + 'static>(tasks: Vec<Task<T>>) -> Task<Vec<T>> {
    let result: Task<Vec<T>> = Task::pending();
    if tasks.is_empty() {
        result.settle(Vec::new());
    }
    let values = Rc::new(RefCell::new(vec![None; tasks.len()]));
    for (index, task) in tasks.iter().enumerate() {
        let (values, result) = (values.clone(), result.clone());
        task.then(move |value| {
            let all: Option<Vec<T>> = {
                let mut values = values.borrow_mut();
                if let Some(slot) = values.get_mut(index) {
                    *slot = Some(value.clone());
                }
                values.iter().cloned().collect()
            };
            if let Some(all) = all {
                result.settle(all);
            }
        });
    }
    result
}

/// `Promise.all` of promises that can reject: the first rejection, in the order the reactions
/// run, settles it. The other promises are not dropped and their work goes on.
pub fn try_all<T: Clone + 'static, E: Clone + 'static>(
    tasks: Vec<Task<Result<T, E>>>,
) -> Task<Result<Vec<T>, E>> {
    let result: Task<Result<Vec<T>, E>> = Task::pending();
    if tasks.is_empty() {
        result.settle(Ok(Vec::new()));
    }
    let values = Rc::new(RefCell::new(vec![None; tasks.len()]));
    for (index, task) in tasks.iter().enumerate() {
        let (values, result) = (values.clone(), result.clone());
        task.then(move |value| match value {
            Ok(value) => {
                let all: Option<Vec<T>> = {
                    let mut values = values.borrow_mut();
                    if let Some(slot) = values.get_mut(index) {
                        *slot = Some(value.clone());
                    }
                    values.iter().cloned().collect()
                };
                if let Some(all) = all {
                    result.settle(Ok(all));
                }
            }
            Err(error) => result.settle(Err(error.clone())),
        });
    }
    result
}
