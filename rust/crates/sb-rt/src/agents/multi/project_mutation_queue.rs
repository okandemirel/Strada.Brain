//! `agents/multi/project-mutation-queue.ts`: one keep or undo of a project at a time in this
//! process, first come first served.

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;

use sb_js::path;
use sb_log::runtime_paths::safe_current_working_directory;

use crate::{Task, start};

thread_local! {
    /// By resolved root: what the last caller in line settles when it is done.
    static PROJECT_MUTATIONS: RefCell<HashMap<String, (u64, Task<()>)>> = RefCell::default();
    static LAST: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Releases the caller's place however its work ends.
struct Release<'a> {
    key: &'a str,
    ticket: u64,
    mine: Task<()>,
}

impl Drop for Release<'_> {
    fn drop(&mut self) {
        self.mine.settle(());
        // Only the last waiter clears the entry.
        PROJECT_MUTATIONS.with_borrow_mut(|queue| {
            if queue
                .get(self.key)
                .is_some_and(|(at, _)| *at == self.ticket)
            {
                queue.remove(self.key);
            }
        });
    }
}

/// `await withProjectMutation(root, run)` is `start(with_project_mutation(root, run)).await`.
pub async fn with_project_mutation<T, F>(project_root: &str, run: impl FnOnce() -> F) -> T
where
    T: Clone + 'static,
    F: Future<Output = T> + 'static,
{
    let key = path::resolve(&[project_root], || safe_current_working_directory("/"));
    let ticket = LAST.get() + 1;
    LAST.set(ticket);
    let mine: Task<()> = Task::pending();
    let previous = PROJECT_MUTATIONS
        .with_borrow_mut(|queue| queue.insert(key.clone(), (ticket, mine.clone())));
    if let Some((_, previous)) = previous {
        previous.await;
    }
    let _release = Release {
        key: &key,
        ticket,
        mine,
    };
    start(run()).await
}
