//! What a task's retry and replan lineage says.

use std::collections::HashSet;

use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_js::JsString;
use sb_js::jsre::RegExp;
use sb_js::number::{js_max, to_number};
use sb_log::logger::Level;

use super::log;
use super::ports::ExecutorTasks;
use super::scheduler::BackgroundExecutor;
use crate::tasks::lineage_state::{Row, RowReader, lineage_cancelled};
use crate::tasks::mission_wake::stale_wake_reason;

struct Rows<'a>(&'a dyn ExecutorTasks);

impl RowReader for Rows<'_> {
    fn row(&self, task_id: &str) -> Result<Option<Row>, AppError> {
        Ok(self.0.get_status(task_id)?.as_ref().map(Row::from))
    }
}

/// The number the first group of `source` matches in `text`.
pub(super) fn counted(text: &JsString, source: &str) -> Option<f64> {
    let mut re = RegExp::from_str(source, "").ok()?;
    let found = re.exec(text.units())?;
    let group = found.captures.get(1).copied().flatten()?;
    let digits = String::from_utf16_lossy(&text.units()[group.0..group.1]);
    Some(to_number(&digits))
}

pub(super) const CARRY_RE: &str =
    r"Auto-retry \d+\/\d+ in ~\d+s\. Restart re-arm — failure retries still at (\d+)\/\d+\.";
pub(super) const MARKER_RE: &str = r"Auto-retry (\d+)\/\d+ in ~\d+s";

impl BackgroundExecutor {
    /// The highest retry count recorded anywhere above this task.
    pub(super) fn retry_count_from_lineage(&self, task: &Task) -> Result<f64, AppError> {
        let mut highest = 0.0;
        let mut seen = HashSet::from([task.id.clone()]);
        let read = |id: &str| match self.manager() {
            Some(manager) => manager.get_status(id),
            None => Ok(None),
        };
        let mut current = match task.parent_id.as_deref().filter(|p| !p.is_empty()) {
            Some(parent) => read(parent)?,
            None => None,
        };
        while let Some(row) = current.take() {
            if !seen.insert(row.id.clone()) {
                break;
            }
            let text = row.result.unwrap_or_default();
            // The anchored carry first: prose that merely holds the sentence sets nothing.
            let count = counted(&text, CARRY_RE)
                .or_else(|| counted(&text, MARKER_RE))
                .unwrap_or(0.0);
            highest = js_max(highest, count);
            let Some(parent) = row.parent_id.filter(|p| !p.is_empty()) else {
                break;
            };
            current = read(&parent)?;
        }
        Ok(highest)
    }

    /// Which mission a task belongs to, for the restart re-arm.
    pub(super) fn mission_identity(task: &Task, root_prompt: Option<&JsString>) -> JsString {
        if let Some(goal) = task.goal_root_id.as_deref().filter(|g| !g.is_empty()) {
            return JsString::from(format!("goal:{goal}").as_str());
        }
        let prompt = root_prompt.unwrap_or(&task.prompt);
        let block: JsString = "\n\nPREVIOUS ATTEMPT PROGRESS (".into();
        let end = prompt.index_of(&block, 0).unwrap_or(prompt.len());
        let mut identity = JsString::from("prompt:");
        identity.push(&JsString::from_units(
            sb_js::trim_units(&prompt.units()[..end]).to_vec(),
        ));
        identity
    }

    /// The task at the root of a retry or replan lineage.
    pub(super) fn lineage_root_task_id(&self, task: &Task) -> Result<String, AppError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(stub) = self.stubs.get().lineage_root_task_id {
            return Ok(stub(task));
        }
        let manager = self.manager();
        if let Some(manager) = &manager
            && let Some(persisted) = manager.find_lineage_root_id(&task.id)
            && let Some(persisted) = persisted?.filter(|p| !p.is_empty())
        {
            return Ok(persisted);
        }
        // A visited set, not a depth cap: a cap names a different root each generation.
        let mut id = task.id.clone();
        let mut parent_id = task.parent_id.clone();
        let mut walked = HashSet::from([id.clone()]);
        while let Some(parent) = parent_id.filter(|p| !p.is_empty()) {
            let parent = match &manager {
                Some(manager) => manager.get_status(&parent)?,
                None => None,
            };
            let Some(parent) = parent else { break };
            if !walked.insert(parent.id.clone()) {
                break;
            }
            id = parent.id;
            parent_id = parent.parent_id;
        }
        Ok(id)
    }

    /// The newest task of the lineage, if readable.
    pub(super) fn lineage_tip_of(&self, task: &Task) -> Option<Task> {
        #[cfg(any(test, feature = "test-hooks"))]
        if self.stubs.get().no_lineage_tip {
            return None;
        }
        let manager = self.manager()?;
        let root = self.lineage_root_task_id(task).ok()?;
        manager.find_latest_lineage_task(&root).ok().flatten()
    }

    /// True when a mission timer woke after its mission was cancelled or taken over.
    pub(super) fn wake_is_stale(&self, task: &Task) -> bool {
        let why = if self.is_lineage_cancelled(task) {
            Some("the lineage was cancelled".to_owned())
        } else {
            let manager = self.manager();
            let rows = manager.as_deref().map(Rows);
            let tip = self.lineage_tip_of(task).as_ref().map(Row::from);
            stale_wake_reason(
                rows.as_ref().map(|r| r as &dyn RowReader),
                &task.id,
                tip.as_ref(),
            )
        };
        if let Some(why) = &why {
            log::safe(
                Level::Info,
                "Mission timer dropped",
                &[
                    ("taskId", task.id.as_str().into()),
                    ("why", why.as_str().into()),
                ],
            );
        }
        why.is_some()
    }

    /// True when any task of the lineage was deliberately cancelled.
    pub(super) fn is_lineage_cancelled(&self, task: &Task) -> bool {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(stubbed) = self.stubs.get().is_lineage_cancelled {
            return stubbed;
        }
        let manager = self.manager();
        let rows = manager.as_deref().map(Rows);
        lineage_cancelled(
            rows.as_ref().map(|r| r as &dyn RowReader),
            &Row::from(task),
            || Ok(self.lineage_tip_of(task).as_ref().map(Row::from)),
        )
    }

    /// How many nodes of this goal tree are complete, across every round.
    pub(super) fn completed_node_count(&self, root_id: &str) -> Option<f64> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(stub) = self.stubs.get().completed_node_count {
            return stub();
        }
        let tree = self.goal_storage.as_ref()?.get_tree(root_id).ok()??;
        let done = tree
            .nodes
            .iter()
            .map(|(_, node)| node)
            .filter(|node| node.status.as_str() == TaskStatus::Completed.as_str())
            .count();
        Some(done as f64)
    }
}
