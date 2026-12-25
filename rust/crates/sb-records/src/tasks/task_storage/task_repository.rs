//! One task's row and its progress, and the listings over the rows.

use sb_contracts::tasks::types::{ProgressEntry, Task, TaskCancelReason, TaskStatus};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_values::tasks::interruption::{SUPERSEDED_BY_RETRY, system_interrupted};

use super::row_codec::{
    js_string, number, row_to_task, serialize_attachments, serialize_user_content,
};
use super::schema::*;
use super::{Result, TaskStorage, text};
use crate::host::date_now;
use crate::tasks::chat_work_store::Outcome;

fn optional(value: Option<&str>) -> Value {
    value.map_or(Value::Null, Value::from)
}

fn optional_js(value: Option<&JsString>) -> Value {
    value.map_or(Value::Null, |s| Value::String(s.clone()))
}

impl TaskStorage {
    pub fn save(&self, task: &Task) -> Result<()> {
        self.ensure_connection()?;
        let statement = self.statement(INSERT_TASK)?;
        let params = vec![
            text(&task.id),
            text(&task.chat_id),
            text(&task.channel_type),
            optional(task.conversation_id.as_deref()),
            optional(task.user_id.as_deref()),
            optional(task.goal_root_id.as_deref()),
            Value::String(task.title.clone()),
            text(task.status.as_str()),
            Value::String(task.prompt.clone()),
            optional_js(task.result.as_ref()),
            optional_js(task.error.as_ref()),
            optional(task.origin.map(|o| o.as_str())),
            optional(task.trigger_name.as_deref()),
            Value::Number(if task.force_shared_planning == Some(true) {
                1.0
            } else {
                0.0
            }),
            serialize_user_content(task.user_content.as_ref())?,
            serialize_attachments(task.attachments.as_deref())?,
            Value::Number(task.created_at),
            Value::Number(task.updated_at),
            task.completed_at.map_or(Value::Null, Value::Number),
            optional(task.parent_id.as_deref()),
            optional(task.workspace_policy.map(|p| p.as_str())),
            optional(task.cancel_reason.map(|r| r.as_str())),
            optional(task.supervisor_mode.map(|m| m.as_str())),
            optional(task.agent_id.as_deref()),
            optional(task.campaign_id.as_deref()),
        ];
        statement.run(params)?;
        // A continuation shares its parent's chat lineage, however it is submitted.
        let campaign = task.campaign_id.as_deref().is_some_and(|c| !c.is_empty());
        let daemon = task.origin.is_some_and(|o| o.as_str() == "daemon");
        if let Some(parent) = task.parent_id.as_deref().filter(|p| !p.is_empty())
            && !campaign
            && !daemon
        {
            self.chat_work("inherit")?.inherit(parent, &task.id)?;
        }
        Ok(())
    }

    /// Cancel with the reason its descendants will read.
    pub fn mark_cancelled(&self, id: &str, reason: Option<TaskCancelReason>) -> Result<()> {
        self.ensure_connection()?;
        let statement = self.statement(UPDATE_CANCELLED)?;
        statement.run(vec![
            text(TaskStatus::Cancelled.as_str()),
            optional(reason.map(|r| r.as_str())),
            Value::Number(date_now()),
            text(id),
        ])?;
        Ok(())
    }

    /// Retire a paused row a continuation has taken over; `updated_at` is left alone. `false`
    /// when the row is no longer paused.
    pub fn mark_superseded(&self, id: &str) -> Result<bool> {
        self.ensure_connection()?;
        let changes = self.statement(MARK_SUPERSEDED)?.run(vec![
            text(TaskStatus::Cancelled.as_str()),
            text("superseded"),
            text(id),
            text(TaskStatus::Paused.as_str()),
        ])?;
        Ok(changes > 0)
    }

    pub fn load(&self, id: &str) -> Result<Option<Task>> {
        self.ensure_connection()?;
        let row = self.statement(GET_TASK)?.get(vec![text(id)])?;
        row.map(|row| self.task_of(&row, true)).transpose()
    }

    pub fn update_status(&self, id: &str, status: TaskStatus) -> Result<()> {
        self.ensure_connection()?;
        let statement = self.statement(UPDATE_STATUS)?;
        statement.run(vec![
            text(status.as_str()),
            Value::Number(date_now()),
            text(id),
        ])?;
        Ok(())
    }

    /// Returns the stored result: it says what was approved from earlier yes answers.
    pub fn update_result(&self, id: &str, result: &JsString) -> Result<JsString> {
        self.ensure_connection()?;
        let note = self.chat_work("settle")?.settle(id, Outcome::Completed)?;
        let mut stored = result.clone();
        if let Some(note) = note.filter(|n| !n.is_empty()) {
            stored.push_str("\n\n");
            stored.push_str(&note);
        }
        let statement = self.statement(UPDATE_RESULT)?;
        statement.run(vec![
            Value::String(stored.clone()),
            text(TaskStatus::Completed.as_str()),
            Value::Number(date_now()),
            Value::Number(date_now()),
            text(id),
        ])?;
        Ok(stored)
    }

    pub fn update_error(&self, id: &str, error: &JsString) -> Result<()> {
        self.ensure_connection()?;
        let statement = self.statement(UPDATE_ERROR)?;
        statement.run(vec![
            Value::String(error.clone()),
            text(TaskStatus::Failed.as_str()),
            Value::Number(date_now()),
            Value::Number(date_now()),
            text(id),
        ])?;
        // A restart, a shutdown and /retry write their reason here too; the task did not fail.
        if !system_interrupted(Some(error)) && *error != *SUPERSEDED_BY_RETRY {
            self.chat_work("settle")?.settle(id, Outcome::Failed)?;
        }
        Ok(())
    }

    /// `false` when nothing was written: the task is cancelled, and a cancel is final.
    pub fn update_blocked(&self, id: &str, result: &JsString) -> Result<bool> {
        self.ensure_connection()?;
        let statement = self.statement(UPDATE_BLOCKED)?;
        let changes = statement.run(vec![
            Value::String(result.clone()),
            text(TaskStatus::Blocked.as_str()),
            Value::Number(date_now()),
            Value::Number(date_now()),
            text(id),
        ])?;
        Ok(changes > 0)
    }

    pub fn update_goal_root(&self, id: &str, goal_root_id: &str) -> Result<()> {
        self.ensure_connection()?;
        let statement = self.statement(UPDATE_GOAL_ROOT)?;
        statement.run(vec![
            text(goal_root_id),
            Value::Number(date_now()),
            text(id),
        ])?;
        Ok(())
    }

    /// Persist the mechanical test verdict derived at settle time.
    pub fn set_verification(&self, id: &str, verdict_json: &JsString) -> Result<()> {
        self.ensure_connection()?;
        let params = [Value::String(verdict_json.clone()), text(id)];
        self.run_unprepared(
            "UPDATE tasks SET verification_json = ? WHERE id = ?",
            params,
        )
    }

    pub fn add_progress(&self, id: &str, message: &JsString) -> Result<()> {
        self.ensure_connection()?;
        let now = date_now();
        self.statement(INSERT_PROGRESS)?.run(vec![
            text(id),
            Value::Number(now),
            Value::String(message.clone()),
        ])?;
        self.statement(TOUCH_TASK)?
            .run(vec![Value::Number(now), text(id)])?;
        Ok(())
    }

    /// Bump `updated_at` without a progress row.
    pub fn touch(&self, id: &str) -> Result<()> {
        self.ensure_connection()?;
        let statement = self.statement(TOUCH_TASK)?;
        statement.run(vec![Value::Number(date_now()), text(id)])?;
        Ok(())
    }

    // ─── Queries ──────────────────────────────────────────────────────────────

    pub fn list_executing(&self) -> Result<Vec<Task>> {
        self.list(LIST_EXECUTING, Vec::new(), true)
    }

    pub fn list_by_chat_id(&self, chat_id: &str, limit: Option<f64>) -> Result<Vec<Task>> {
        let params = vec![text(chat_id), Value::Number(limit.unwrap_or(10.0))];
        self.list(LIST_BY_CHAT_ID, params, true)
    }

    /// The question a reply in this conversation would answer. `notices` are the two texts
    /// that mark a question.
    pub fn find_open_question(
        &self,
        channel_type: &str,
        user_id: &str,
        conversation: &str,
        notices: [&JsString; 2],
    ) -> Result<Option<Task>> {
        self.ensure_connection()?;
        let params = vec![
            text(channel_type),
            text(user_id),
            text(conversation),
            Value::String(notices[0].clone()),
            Value::String(notices[1].clone()),
        ];
        let row = self.statement(FIND_OPEN_QUESTION)?.get(params)?;
        row.map(|row| self.task_of(&row, true)).transpose()
    }

    pub fn list_active_by_chat_id(&self, chat_id: &str) -> Result<Vec<Task>> {
        self.list(LIST_ACTIVE_BY_CHAT_ID, vec![text(chat_id)], true)
    }

    pub fn list_recoverable(&self, limit: Option<f64>) -> Result<Vec<Task>> {
        let params = vec![Value::Number(limit.unwrap_or(20.0))];
        self.list(LIST_RECOVERABLE, params, true)
    }

    /// Every unfinished task. `with_progress: Some(false)` skips each row's progress history.
    pub fn load_incomplete(&self, with_progress: Option<bool>) -> Result<Vec<Task>> {
        self.list(LOAD_INCOMPLETE, Vec::new(), with_progress != Some(false))
    }

    // ─── Rows ─────────────────────────────────────────────────────────────────

    pub(super) fn list(
        &self,
        statement: Statement,
        params: Vec<Value>,
        with_progress: bool,
    ) -> Result<Vec<Task>> {
        self.ensure_connection()?;
        let rows = self.statement(statement)?.all(params)?;
        rows.iter()
            .map(|row| self.task_of(row, with_progress))
            .collect()
    }

    pub(super) fn task_of(&self, row: &Object, with_progress: bool) -> Result<Task> {
        let progress = if with_progress {
            self.progress(row)?
        } else {
            Vec::new()
        };
        Ok(row_to_task(row, progress))
    }

    fn progress(&self, task: &Object) -> Result<Vec<ProgressEntry>> {
        let id = task.get("id").cloned().unwrap_or_default();
        let rows = self.statement(GET_PROGRESS)?.all(vec![id])?;
        Ok(rows
            .iter()
            .map(|row| ProgressEntry {
                timestamp: number(row, "timestamp").unwrap_or(0.0),
                message: js_string(row, "message").unwrap_or_default(),
            })
            .collect())
    }
}
