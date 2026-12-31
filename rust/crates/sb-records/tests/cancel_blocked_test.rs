//! Counterparts of the storage cases of `src/tasks/cancel-blocked.test.ts`.
//!
//! `tasks/task-manager.ts` is not ported: `Manager` makes the storage calls its `cancel`,
//! `block` and `appendTaskNotice` make. The secret redaction of the two writes is left out;
//! the texts of these cases hold no secret.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use common::TempDir;
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskStatus};
use sb_js::JsString;
use sb_records::tasks::task_storage::TaskStorage;

struct Manager {
    storage: TaskStorage,
    /// How often `task:blocked` was announced.
    announced: usize,
}

impl Manager {
    /// `cancel`, of a task that is blocked.
    fn cancel(&mut self, id: &str, reason: Option<TaskCancelReason>) -> bool {
        let Some(task) = self.storage.load(id).unwrap() else {
            return false;
        };
        assert_eq!(task.status, TaskStatus::Blocked);
        self.storage.mark_cancelled(id, reason).unwrap();
        true
    }

    fn block(&mut self, id: &str, result: &str) {
        if !self.storage.update_blocked(id, &result.into()).unwrap() {
            return;
        }
        self.announced += 1;
    }

    fn append_task_notice(&mut self, id: &str, notice: &str) {
        let Some(task) = self.storage.load(id).unwrap() else {
            return;
        };
        let existing = task
            .result
            .map(|r| r.to_string_lossy().trim().to_owned())
            .unwrap_or_default();
        let gap = if existing.is_empty() { "" } else { "\n\n" };
        let combined = JsString::from(format!("{existing}{gap}{notice}").as_str());
        if !self.storage.update_blocked(id, &combined).unwrap() {
            return;
        }
        self.announced += 1;
    }
}

fn stays_cancelled(write: impl FnOnce(&mut Manager)) {
    let dir = TempDir::new();
    let storage = TaskStorage::new(sb_sqlite::Db::spawn().unwrap(), dir.join("tasks.db"))
        .with_strada_home(dir.join("home"));
    storage.initialize().unwrap();
    storage
        .save(&Task {
            estimated_cost_usd: None,
            id: "task_c".to_owned(),
            chat_id: "c".to_owned(),
            channel_type: "cli".to_owned(),
            conversation_id: None,
            monitor_scope: None,
            user_id: None,
            goal_root_id: None,
            agent_id: None,
            campaign_id: None,
            title: "t".into(),
            status: TaskStatus::Blocked,
            prompt: "p".into(),
            result: None,
            verification: None,
            error: None,
            progress: Vec::new(),
            created_at: 1.0,
            updated_at: 1.0,
            cancel_reason: None,
            completed_at: None,
            parent_id: None,
            origin: None,
            trigger_name: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_tree: None,
            force_shared_planning: None,
            user_content: None,
            attachments: None,
            orchestrator: None,
        })
        .unwrap();
    let mut manager = Manager {
        storage,
        announced: 0,
    };

    assert!(manager.cancel("task_c", Some(TaskCancelReason::User)));
    write(&mut manager);

    let status = manager.storage.load("task_c").unwrap().map(|t| t.status);
    assert_eq!(status, Some(TaskStatus::Cancelled));
    assert_eq!(manager.announced, 0);
}

#[test]
fn a_cancelled_task_is_not_turned_back_into_a_blocked_task_by_a_block() {
    stays_cancelled(|m| m.block("task_c", "Transient failure. Auto-retry 1/10 in ~30s."));
}

#[test]
fn a_cancelled_task_is_not_turned_back_into_a_blocked_task_by_a_notice() {
    stays_cancelled(|m| m.append_task_notice("task_c", "MISSION STOPPED — needs you."));
}
