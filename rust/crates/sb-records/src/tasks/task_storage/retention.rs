//! Deleting finished lineages, and naming the goal roots whose trees must be kept.

use sb_js::json::Value;
use sb_sqlite::DbError;

use super::row_codec::string;
use super::schema::*;
use super::{Result, TaskStorage};
use crate::host::date_now;
use crate::transaction::transaction;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PruneHistory {
    pub older_than_ms: f64,
    pub max_progress_per_task: f64,
    pub now: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pruned {
    pub tasks: usize,
    pub progress: usize,
}

impl TaskStorage {
    /// Whole finished lineage trees older than the cutoff go, with their progress; every task
    /// keeps its newest progress rows.
    pub fn prune_history(&self, options: PruneHistory) -> Result<Pruned> {
        self.ensure_connection()?;
        let cutoff = options.now.unwrap_or_else(date_now) - options.older_than_ms;
        let stale = self.statement(STALE_LINEAGE_TASK_IDS)?.sql();
        let delete_progress = self.statement(DELETE_PROGRESS_FOR_TASK)?.sql();
        let delete_task = self.statement(DELETE_TASK)?.sql();
        let trim = self.statement(TRIM_PROGRESS)?.sql();
        let max = options.max_progress_per_task;
        self.on_database(move |c| {
            transaction::<_, DbError>(c, || {
                let ids = sb_sqlite::all(c, stale, &[Value::Number(cutoff)])?;
                let mut pruned = Pruned::default();
                for row in &ids {
                    let id = [Value::from(string(row, "id").unwrap_or_default())];
                    pruned.progress += sb_sqlite::run(c, delete_progress, &id)?;
                    pruned.tasks += sb_sqlite::run(c, delete_task, &id)?;
                }
                pruned.progress += sb_sqlite::run(c, trim, &[Value::Number(max)])?;
                Ok(pruned)
            })
        })
    }

    /// Every goal root campaign work references, and every root a task touched at or after
    /// `since` references; each once, in the order the query gives them.
    pub fn goal_roots_to_retain(&self, since: f64) -> Result<Vec<String>> {
        self.ensure_connection()?;
        let rows = self
            .statement(GOAL_ROOTS_TO_RETAIN)?
            .all(vec![Value::Number(since)])?;
        Ok(rows
            .iter()
            .map(|row| string(row, "goal_root_id").unwrap_or_default())
            .collect())
    }
}
