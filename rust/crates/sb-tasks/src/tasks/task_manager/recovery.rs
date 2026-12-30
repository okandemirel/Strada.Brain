//! Startup recovery, retention and shutdown.

use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_js::JsString;
use sb_log::logger::Meta;
use sb_records::tasks::task_storage::PruneHistory;
use sb_rt::date_now;
use sb_values::tasks::interruption::mark_system_interruption;

use super::events::TaskEvent;
use super::lifecycle::TaskManager;
use crate::Error;
use crate::js::{Level, log, log_meta};

/// Finished lineages untouched for this long are pruned at boot (TSK-12).
const TASK_RETENTION_MS: f64 = 30.0 * 24.0 * 60.0 * 60.0 * 1000.0;
/// Progress rows kept per task (the newest).
const MAX_PROGRESS_ROWS_PER_TASK: f64 = 500.0;
/// A goal tree still `executing` or `paused` after this long without a change is a leftover.
const STALE_GOAL_TREE_MS: f64 = 90.0 * 24.0 * 60.0 * 60.0 * 1000.0;

const SHUTDOWN_REASON: &str =
    "Task interrupted by system shutdown. Resume is available after restart.";

fn is_daemon(task: &Task) -> bool {
    task.origin.map(|o| o.as_str()) == Some("daemon")
}

impl TaskManager {
    /// Recover incomplete tasks on startup: the LLM conversations cannot be resumed.
    ///
    /// # Errors
    ///
    /// What the stores or a listener threw.
    pub fn recover_on_startup(&self) -> Result<(), Error> {
        // The pass runs once; nothing reads the record after it.
        let submitted_here = self.submitted_here.borrow_mut().take().unwrap_or_default();
        self.prune_history();
        let incomplete = self.storage.load_incomplete(None)?;

        if incomplete.is_empty() {
            return Ok(());
        }

        log(
            Level::Info,
            "Recovering incomplete tasks on startup",
            [("count", (incomplete.len() as f64).into())],
        );

        for task in &incomplete {
            // A task THIS process submitted is live, not interrupted.
            if submitted_here.contains(&task.id) {
                log(
                    Level::Info,
                    "Recovery left a task alone — it was submitted by this process",
                    [
                        ("taskId", task.id.as_str().into()),
                        ("status", task.status.as_str().into()),
                    ],
                );
                continue;
            }
            if is_daemon(task) {
                self.storage.update_error(
                    &task.id,
                    &mark_system_interruption(&JsString::from(
                        "Task interrupted by system restart. The daemon will recreate it if still needed.",
                    )),
                )?;
                self.set_tree_status(task, "failed")?;
                log(
                    Level::Warn,
                    "Task marked as failed on recovery",
                    [
                        ("taskId", task.id.as_str().into()),
                        ("previousStatus", task.status.as_str().into()),
                    ],
                );
                continue;
            }
            // A paused row a newer task already continued is retired, not re-paused.
            if self.retire_if_superseded(task) {
                continue;
            }

            let has_tree = task
                .goal_root_id
                .as_deref()
                .is_some_and(|id| !id.is_empty());
            let reason = mark_system_interruption(&JsString::from(if has_tree {
                "Task interrupted by system restart. Resume is available from the monitor and will continue from the saved plan."
            } else {
                "Task interrupted by system restart. Resume is available and will continue from the strongest checkpoint."
            }));
            // `update_error` forces status=failed, so it must run BEFORE the status is set.
            self.storage.update_error(&task.id, &reason)?;
            self.storage.update_status(&task.id, TaskStatus::Paused)?;
            self.set_tree_status(task, "paused")?;
            self.emit(&TaskEvent::Paused {
                task_id: task.id.clone(),
            })?;
            log(
                Level::Warn,
                "Task marked as paused on recovery",
                [
                    ("taskId", task.id.as_str().into()),
                    ("previousStatus", task.status.as_str().into()),
                    ("recoverable", true.into()),
                ],
            );
        }
        Ok(())
    }

    fn set_tree_status(&self, task: &Task, status: &str) -> Result<(), Error> {
        let root = task.goal_root_id.as_deref().filter(|id| !id.is_empty());
        if let (Some(root), Some(goals)) = (root, &self.goal_storage) {
            goals.update_tree_status(root, status)?;
        }
        Ok(())
    }

    /// Boot-time retention for the task tables. Best-effort.
    fn prune_history(&self) {
        match self.storage.prune_history(PruneHistory {
            older_than_ms: TASK_RETENTION_MS,
            max_progress_per_task: MAX_PROGRESS_ROWS_PER_TASK,
            now: None,
        }) {
            Ok(pruned) if pruned.tasks > 0 || pruned.progress > 0 => {
                let mut meta = Meta::new();
                meta.insert("tasks", pruned.tasks as f64);
                meta.insert("progress", pruned.progress as f64);
                log_meta(Level::Info, "Pruned finished task history", meta);
            }
            Ok(_) => {}
            Err(error) => log(
                Level::Warn,
                "Task history pruning failed",
                [("error", error.to_string().into())],
            ),
        }
        // Goal trees stuck executing or paused (TSK-20). Campaign work and trees a recently
        // touched task references are kept.
        let Some(goals) = &self.goal_storage else {
            return;
        };
        let pruned = || -> Result<usize, Error> {
            let keep = self
                .storage
                .goal_roots_to_retain(date_now() - STALE_GOAL_TREE_MS)?;
            let keep = keep.into_iter().collect();
            Ok(goals.prune_stale_active_trees(STALE_GOAL_TREE_MS, &keep, None)?)
        };
        match pruned() {
            Ok(trees) if trees > 0 => log(
                Level::Info,
                "Pruned stale executing/paused goal trees",
                [("trees", (trees as f64).into())],
            ),
            Ok(_) => {}
            Err(error) => log(
                Level::Warn,
                "Goal tree pruning failed",
                [("error", error.message().into())],
            ),
        }
    }

    /// Fail active tasks during a graceful shutdown.
    ///
    /// # Errors
    ///
    /// What the stores or a listener threw.
    pub fn fail_active_tasks_on_shutdown(&self, reason: Option<&JsString>) -> Result<(), Error> {
        // STAMPED, so a reader can tell the system's own interruption from a task that merely
        // mentions one.
        let reason =
            mark_system_interruption(&reason.map_or_else(|| SHUTDOWN_REASON.into(), Clone::clone));
        let active = self.storage.load_incomplete(None)?;

        if active.is_empty() {
            return Ok(());
        }

        log(
            Level::Info,
            "Failing active tasks on shutdown",
            [("count", (active.len() as f64).into())],
        );

        for task in &active {
            self.abort(&task.id);

            if is_daemon(task) {
                self.storage.update_error(&task.id, &reason)?;
                self.set_tree_status(task, "failed")?;
                self.emit(&TaskEvent::Failed {
                    task_id: task.id.clone(),
                    error: reason.clone(),
                })?;
                log(
                    Level::Warn,
                    "Task marked as failed on shutdown",
                    [
                        ("taskId", task.id.as_str().into()),
                        ("previousStatus", task.status.as_str().into()),
                        ("recoverable", false.into()),
                    ],
                );
                continue;
            }

            self.storage.update_blocked(&task.id, &reason)?;
            self.set_tree_status(task, "blocked")?;
            self.emit(&TaskEvent::Blocked {
                task_id: task.id.clone(),
                result: reason.clone(),
            })?;
            log(
                Level::Warn,
                "Task marked as blocked on shutdown",
                [
                    ("taskId", task.id.as_str().into()),
                    ("previousStatus", task.status.as_str().into()),
                    ("recoverable", true.into()),
                ],
            );
        }
        Ok(())
    }
}
