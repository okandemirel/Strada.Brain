//! Reading tasks.

use std::collections::HashSet;

use sb_contracts::tasks::types::{Task, TaskId, TaskStatus};
use sb_js::JsString;
use sb_records::tasks::task_storage::UserChat;
use sb_rt::date_now;

use super::lifecycle::TaskManager;
use crate::Error;
use crate::js::test;

impl TaskManager {
    /// Get the current status of a task.
    pub fn get_status(&self, task_id: &str) -> Result<Option<Task>, Error> {
        Ok(self.storage.load(task_id)?)
    }

    /// The newest task in the retry/resume lineage rooted at `task_id`.
    pub fn find_latest_lineage_task(&self, task_id: &str) -> Result<Option<Task>, Error> {
        Ok(self.storage.find_latest_descendant(task_id)?)
    }

    /// True when `task_id` is `root_id` itself or a retry/resume descendant of it.
    pub fn is_in_lineage(&self, root_id: &str, task_id: &str) -> Result<bool, Error> {
        if root_id == task_id {
            return Ok(true);
        }
        Ok(self.storage.lineage_contains(root_id, task_id)?)
    }

    /// Stable root id of the retry lineage `task_id` belongs to.
    pub fn find_lineage_root_id(&self, task_id: &str) -> Result<Option<TaskId>, Error> {
        Ok(self.storage.find_lineage_root_id(task_id)?)
    }

    /// Was any task in this lineage TREE stopped deliberately?
    pub fn lineage_has_deliberate_stop(&self, task_id: &str) -> Result<bool, Error> {
        let root = self.storage.find_lineage_root_id(task_id)?;
        let root = root.as_deref().unwrap_or(task_id);
        Ok(self.storage.lineage_has_deliberate_stop(root)?)
    }

    /// Every unfinished task descending from this one, at any depth.
    pub fn list_live_in_lineage(&self, task_id: &str) -> Vec<Task> {
        let live = || -> Result<Vec<Task>, Error> {
            let root = self.storage.find_lineage_root_id(task_id)?;
            let root = root.as_deref().unwrap_or(task_id);
            Ok(self.storage.list_live_in_lineage(root)?)
        };
        live().unwrap_or_default()
    }

    /// The chat a person most recently talked in.
    pub fn find_latest_user_chat(&self) -> Result<Option<UserChat>, Error> {
        Ok(self.storage.find_latest_user_chat()?)
    }

    /// Recent tasks of a chat (active + recently completed); the limit defaults to 10.
    pub fn list_tasks(&self, chat_id: &str, limit: Option<f64>) -> Result<Vec<Task>, Error> {
        Ok(self
            .storage
            .list_by_chat_id(chat_id, Some(limit.unwrap_or(10.0)))?)
    }

    /// The unanswered question a reply in this conversation would answer.
    pub fn open_question(
        &self,
        channel_type: &str,
        user_id: &str,
        conversation: &str,
        notices: [&JsString; 2],
    ) -> Result<Option<Task>, Error> {
        Ok(self
            .storage
            .find_open_question(channel_type, user_id, conversation, notices)?)
    }

    /// Executing tasks whose last progress signal is older than the cutoff.
    pub fn list_stuck_executing(&self, older_than_ms: f64) -> Result<Vec<Task>, Error> {
        let cutoff = date_now() - older_than_ms;
        let mut tasks = self.storage.list_executing()?;
        tasks.retain(|task| task.updated_at < cutoff);
        Ok(tasks)
    }

    /// The active tasks of a chat.
    pub fn list_active_tasks(&self, chat_id: &str) -> Result<Vec<Task>, Error> {
        Ok(self.storage.list_active_by_chat_id(chat_id)?)
    }

    /// All currently active tasks, newest first.
    pub fn list_all_active_tasks(&self) -> Result<Vec<Task>, Error> {
        Ok(self.storage.load_incomplete(None)?)
    }

    /// User tasks a restart parked as `paused` and nobody resumed; the limit defaults to 20.
    pub fn list_paused_by_restart(&self, limit: Option<f64>) -> Result<Vec<Task>, Error> {
        let mut tasks = self.storage.load_incomplete(None)?;
        tasks.retain(|task| {
            task.status == TaskStatus::Paused
                && task.origin.map(|o| o.as_str()) != Some("daemon")
                && test(
                    "interrupted by system restart",
                    "i",
                    task.error.as_ref().map_or(&[][..], JsString::units),
                )
        });
        tasks.truncate(slice_end(tasks.len(), limit.unwrap_or(20.0)));
        Ok(tasks)
    }

    pub fn list_recoverable_tasks(&self, limit: Option<f64>) -> Result<Vec<Task>, Error> {
        let mut tasks = self.storage.list_recoverable(Some(limit.unwrap_or(20.0)))?;
        tasks.retain(|task| task.channel_type != "daemon");
        Ok(tasks)
    }

    /// Active user-facing tasks across chats. Daemon tasks are left out, and so are `paused` and
    /// `waiting_for_input` rows, which are parked on a person.
    pub fn count_active_foreground_tasks(
        &self,
        excluded_chat_ids: &[String],
    ) -> Result<usize, Error> {
        let excluded: HashSet<&str> = excluded_chat_ids.iter().map(String::as_str).collect();
        Ok(self
            .storage
            .load_incomplete(Some(false))?
            .iter()
            .filter(|task| {
                task.channel_type != "daemon"
                    && !excluded.contains(task.chat_id.as_str())
                    && matches!(
                        task.status,
                        TaskStatus::Pending | TaskStatus::Planning | TaskStatus::Executing
                    )
            })
            .count())
    }

    /// Whether any foreground user task is currently active.
    pub fn has_active_foreground_tasks(&self, excluded_chat_ids: &[String]) -> Result<bool, Error> {
        Ok(self.count_active_foreground_tasks(excluded_chat_ids)? > 0)
    }
}

/// The end index `array.slice(0, end)` uses.
fn slice_end(length: usize, end: f64) -> usize {
    let length = length as f64;
    let end = if end.is_nan() { 0.0 } else { end.trunc() };
    let end = if end < 0.0 {
        (length + end).max(0.0)
    } else {
        end.min(length)
    };
    end as usize
}
