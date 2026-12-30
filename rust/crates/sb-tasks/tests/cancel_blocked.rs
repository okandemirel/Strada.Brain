//! The `TaskManager.cancel` cases of `src/tasks/cancel-blocked.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::tasks::types::{Task, TaskStatus};

use support::{Stores, run, task};

/// A task of this status, cancelled: what `cancel` returned, the rows written and the status
/// left.
fn cancel(status: TaskStatus) -> (bool, Vec<String>, TaskStatus) {
    let stores = Stores::new();
    stores.save(&Task {
        status,
        chat_id: "c".to_owned(),
        ..task("task_1")
    });
    stores.watch_writes();
    let (manager, _) = stores.manager();
    let done = manager.cancel("task_1", None).unwrap();
    (done, stores.writes(), stores.load("task_1").status)
}

#[test]
fn cancels_a_blocked_task_so_its_continuations_stop() {
    run(async {
        let (done, writes, status) = cancel(TaskStatus::Blocked);
        assert!(done);
        assert_eq!(writes, ["task_1"]);
        assert_eq!(status, TaskStatus::Cancelled);
    });
}

#[test]
fn still_refuses_a_task_that_already_finished() {
    run(async {
        for finished in [
            TaskStatus::Completed,
            TaskStatus::Failed,
            TaskStatus::Cancelled,
        ] {
            let (done, writes, status) = cancel(finished);
            assert!(!done);
            assert!(writes.is_empty());
            assert_eq!(status, finished);
        }
    });
}
