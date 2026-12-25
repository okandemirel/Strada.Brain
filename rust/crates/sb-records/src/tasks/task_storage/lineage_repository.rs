//! The questions asked over `parent_id` lineages and goal roots.

use sb_contracts::tasks::types::{Task, TaskId};

use super::row_codec::string;
use super::schema::*;
use super::{Result, TaskStorage, text};

/// The chat a real person most recently talked in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserChat {
    pub chat_id: String,
    pub channel_type: String,
}

impl TaskStorage {
    fn one(&self, statement: Statement, id: &str) -> Result<Option<Task>> {
        self.ensure_connection()?;
        let row = self.statement(statement)?.get(vec![text(id)])?;
        row.map(|row| self.task_of(&row, true)).transpose()
    }

    pub fn find_latest_by_goal_root(&self, goal_root_id: &str) -> Result<Option<Task>> {
        self.one(FIND_LATEST_BY_GOAL_ROOT, goal_root_id)
    }

    /// Newest task in the lineage rooted at `root_id`, the root itself when nothing retried it.
    pub fn find_latest_descendant(&self, root_id: &str) -> Result<Option<Task>> {
        self.one(FIND_LATEST_DESCENDANT, root_id)
    }

    /// Whether `task_id` is `root_id` or a descendant of it.
    pub fn lineage_contains(&self, root_id: &str, task_id: &str) -> Result<bool> {
        self.ensure_connection()?;
        let params = vec![text(root_id), text(task_id)];
        Ok(self.statement(LINEAGE_CONTAINS)?.get(params)?.is_some())
    }

    pub fn find_latest_user_chat(&self) -> Result<Option<UserChat>> {
        self.ensure_connection()?;
        let row = self.statement(FIND_LATEST_USER_CHAT)?.get(Vec::new())?;
        Ok(row.map(|row| UserChat {
            chat_id: string(&row, "chat_id").unwrap_or_default(),
            channel_type: string(&row, "channel_type").unwrap_or_default(),
        }))
    }

    /// The ancestor of `task_id` that has no parent.
    pub fn find_lineage_root_id(&self, task_id: &str) -> Result<Option<TaskId>> {
        self.ensure_connection()?;
        let row = self
            .statement(FIND_LINEAGE_ROOT)?
            .get(vec![text(task_id)])?;
        Ok(row.map(|row| string(&row, "id").unwrap_or_default()))
    }

    /// Whether a person stopped anything anywhere in this lineage tree.
    pub fn lineage_has_deliberate_stop(&self, root_id: &str) -> Result<bool> {
        self.ensure_connection()?;
        let statement = self.statement(LIST_DELIBERATE_STOPS_IN_LINEAGE)?;
        Ok(statement.get(vec![text(root_id)])?.is_some())
    }

    /// Every unfinished task descending from this one, itself included.
    pub fn list_live_in_lineage(&self, root_id: &str) -> Result<Vec<Task>> {
        self.list(LIST_LIVE_IN_LINEAGE, vec![text(root_id)], true)
    }
}
