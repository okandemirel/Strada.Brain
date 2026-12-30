//! One case of `src/tasks/task-manager.test.ts`, in a process of its own: it counts the
//! statements run, through a hook the process has only one of.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::sync::atomic::{AtomicUsize, Ordering};

use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_rt::date_now;
use support::{Stores, run, task};

const DAY_MS: f64 = 86_400_000.0;
static PRUNES: AtomicUsize = AtomicUsize::new(0);

/// The query that finds stale lineages runs once in each pruning of the history.
fn count_prunes(when: &str, sql: &str) {
    if when == "before" && sql.contains("WITH RECURSIVE tree(root, id)") {
        PRUNES.fetch_add(1, Ordering::SeqCst);
    }
}

fn with_status(id: &str, status: TaskStatus) -> Task {
    Task { status, ..task(id) }
}

#[test]
fn counts_foreground_work_without_loading_progress_history_and_prunes_history_at_boot() {
    run(async {
        // With the progress table gone, only a read that leaves progress alone still works.
        let stores = Stores::new();
        stores.save(&task("task_live"));
        let (manager, _) = stores.manager();
        stores.sql("tasks.db", "DROP TABLE task_progress");
        assert_eq!(manager.count_active_foreground_tasks(&[]).unwrap(), 1);
        assert!(manager.list_all_active_tasks().is_err());

        let stores = Stores::new();
        let old = date_now() - 31.0 * DAY_MS;
        stores.save(&Task {
            created_at: old,
            updated_at: old,
            completed_at: Some(old),
            ..with_status("task_old", TaskStatus::Completed)
        });
        let (manager, _) = stores.manager();
        sb_sqlite::on_statement(count_prunes);
        manager.recover_on_startup().unwrap();
        assert_eq!(PRUNES.load(Ordering::SeqCst), 1);
        assert!(manager.get_status("task_old").unwrap().is_none());
    });
}
