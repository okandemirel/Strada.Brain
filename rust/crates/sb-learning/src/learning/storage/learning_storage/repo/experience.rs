//! The `trajectories` table and the verdicts read with it.

use sb_contracts::AppError;
use sb_contracts::learning::types::{Trajectory, TrajectoryReplayCandidate};
use sb_contracts::traits::{
    TrajectoryStore, TrajectoryStoreGetLatestTrajectoryVerdictScoresResultItem1,
    TrajectoryStoreGetTrajectoriesOptions,
};
use sb_js::json::{Object, Value};
use sb_log::Meta;

use super::super::{LearningStorage, Result, rows};
use super::instinct::id_placeholders;
use crate::learning::storage::json_records as records;

pub type TrajectoryScore = TrajectoryStoreGetLatestTrajectoryVerdictScoresResultItem1;
pub type TrajectoryQuery = TrajectoryStoreGetTrajectoriesOptions;

const GET_UNPROCESSED: &str =
    "SELECT * FROM trajectories WHERE processed = 0 ORDER BY created_at ASC LIMIT ?";

pub(in super::super) fn statements() -> [(&'static str, &'static str); 1] {
    [("getUnprocessedTrajectories", GET_UNPROCESSED)]
}

/// The options of `getReplayTrajectoriesForOwner`.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplayQuery {
    pub user_id: String,
    pub project_id: Option<String>,
    pub limit: f64,
}

/// Maps rows, skipping and logging those whose JSON cannot be read; their ids come back.
pub(in super::super) fn parse_rows<T>(
    found: &[Object],
    parse: impl Fn(&Object) -> Result<T>,
    kind: &str,
) -> (Vec<T>, Vec<Value>) {
    let mut items = Vec::new();
    let mut bad_ids = Vec::new();
    let mut first_error = None;
    for row in found {
        match parse(row) {
            Ok(item) => items.push(item),
            Err(error) => {
                bad_ids.push(row.get("id").cloned().unwrap_or_default());
                first_error.get_or_insert(error);
            }
        }
    }
    if let Some(error) = first_error {
        let mut meta = Meta::new();
        meta.insert(
            "ids",
            Value::Array(bad_ids.iter().take(10).cloned().collect()),
        );
        meta.insert("error", Value::String(error.to_string().into()));
        // A log call never fails the read.
        let _ = sb_log::get_logger_safe().warn(
            format!(
                "[LearningStorage] Skipped {} unreadable {kind} row(s)",
                bad_ids.len()
            ),
            Some(meta),
        );
    }
    (items, bad_ids)
}

fn row_to_trajectory(row: &Object) -> Result<Trajectory> {
    Ok(Trajectory {
        id: rows::text(row, "id"),
        session_id: rows::text(row, "session_id"),
        chat_id: rows::filled_text(row, "chat_id"),
        task_run_id: rows::optional_text(row, "task_run_id"),
        user_id: rows::optional_text(row, "user_id"),
        project_id: rows::optional_text(row, "project_id"),
        task_description: rows::jstext(row, "task_description"),
        steps: records::trajectory_steps(&rows::parse(row, "steps")?),
        outcome: records::trajectory_outcome(&rows::parse(row, "outcome")?),
        applied_instinct_ids: records::strings(Some(&rows::parse(row, "applied_instinct_ids")?)),
        created_at: rows::number(row, "created_at"),
        processed: rows::number(row, "processed") == 1.0,
        processing_metadata: None,
    })
}

impl LearningStorage {
    fn first_trajectory(&self, row: Option<Object>) -> Option<Trajectory> {
        let row = row?;
        parse_rows(std::slice::from_ref(&row), row_to_trajectory, "trajectory")
            .0
            .into_iter()
            .next()
    }

    pub fn get_trajectory(&self, id: &str) -> Result<Option<Trajectory>> {
        self.ensure_connection()?;
        let row = self.get("SELECT * FROM trajectories WHERE id = ?", vec![id.into()])?;
        Ok(self.first_trajectory(row))
    }

    /// The score of the strongest, then newest, verdict of each trajectory.
    pub fn get_latest_trajectory_verdict_scores(
        &self,
        trajectory_ids: &[String],
    ) -> Result<Vec<(String, TrajectoryScore)>> {
        self.ensure_connection()?;
        if trajectory_ids.is_empty() {
            return Ok(Vec::new());
        }
        let found = self.all(
            format!(
                "
      SELECT
        trajectory_id,
        judge_type,
        score,
        created_at,
        rowid
      FROM verdicts
      WHERE trajectory_id IN ({})
      ORDER BY
        trajectory_id ASC,
        CASE judge_type
          WHEN 'human' THEN 3
          WHEN 'hybrid' THEN 2
          WHEN 'automated' THEN 1
          WHEN 'self' THEN 0
          ELSE 0
        END DESC,
        created_at DESC,
        rowid DESC
    ",
                id_placeholders(trajectory_ids.len())
            ),
            trajectory_ids.iter().map(|id| id.as_str().into()).collect(),
        )?;
        let mut scores: Vec<(String, TrajectoryScore)> = Vec::new();
        for row in &found {
            let id = rows::text(row, "trajectory_id");
            // The rows of one trajectory are together.
            if scores.last().is_none_or(|(last, _)| *last != id) {
                scores.push((
                    id,
                    TrajectoryScore {
                        score: rows::number(row, "score"),
                        created_at: rows::number(row, "created_at"),
                    },
                ));
            }
        }
        Ok(scores)
    }

    pub fn get_trajectory_by_task_run(
        &self,
        task_run_id: &str,
        chat_id: Option<&str>,
    ) -> Result<Option<Trajectory>> {
        self.ensure_connection()?;
        let row = match chat_id.filter(|c| !c.is_empty()) {
            Some(chat_id) => self.get(
                "SELECT * FROM trajectories WHERE task_run_id = ? AND chat_id = ? ORDER BY created_at DESC LIMIT 1",
                vec![task_run_id.into(), chat_id.into()],
            )?,
            None => self.get(
                "SELECT * FROM trajectories WHERE task_run_id = ? ORDER BY created_at DESC LIMIT 1",
                vec![task_run_id.into()],
            )?,
        };
        Ok(self.first_trajectory(row))
    }

    /// The oldest unprocessed trajectories (10 when no limit is given). An unreadable row is
    /// marked processed so that the next batch moves past it.
    pub fn get_unprocessed_trajectories(&self, limit: Option<f64>) -> Result<Vec<Trajectory>> {
        self.ensure_connection()?;
        self.get_statement("getUnprocessedTrajectories")?;
        let found = self.all(GET_UNPROCESSED, vec![Value::Number(limit.unwrap_or(10.0))])?;
        let (items, bad_ids) = parse_rows(&found, row_to_trajectory, "trajectory");
        self.mark_processed("trajectories", bad_ids)?;
        Ok(items)
    }

    /// The trajectories, newest first.
    pub fn get_trajectories(&self, options: &TrajectoryQuery) -> Result<Vec<Trajectory>> {
        self.ensure_connection()?;
        let mut sql = "SELECT * FROM trajectories WHERE 1=1".to_owned();
        let mut params = Vec::new();
        if let Some(since) = options.since {
            sql.push_str(" AND created_at >= ?");
            params.push(Value::Number(since));
        }
        sql.push_str(" ORDER BY created_at DESC");
        if let Some(limit) = options.limit {
            sql.push_str(" LIMIT ?");
            params.push(Value::Number(limit));
        }
        let found = self.all(sql, params)?;
        Ok(parse_rows(&found, row_to_trajectory, "trajectory").0)
    }

    /// What one owner recorded in one project, newest first, without the steps.
    pub fn get_replay_trajectories_for_owner(
        &self,
        options: &ReplayQuery,
    ) -> Result<Vec<TrajectoryReplayCandidate>> {
        self.ensure_connection()?;
        if sb_js::trim(&options.user_id).is_empty() {
            return Ok(Vec::new());
        }
        let found = self.all(
            "SELECT id, task_description, outcome, created_at FROM trajectories
       WHERE user_id = ? AND project_id IS ?
       ORDER BY created_at DESC LIMIT ?",
            vec![
                options.user_id.as_str().into(),
                rows::optional(options.project_id.as_deref()),
                Value::Number(options.limit),
            ],
        )?;
        let parse = |row: &Object| {
            Ok(TrajectoryReplayCandidate {
                id: rows::text(row, "id"),
                task_description: rows::jstext(row, "task_description"),
                outcome: records::trajectory_outcome(&rows::parse(row, "outcome")?),
                created_at: rows::number(row, "created_at"),
            })
        };
        Ok(parse_rows(&found, parse, "trajectory").0)
    }

    pub fn mark_trajectories_processed(&self, ids: &[String]) -> Result<()> {
        self.mark_processed(
            "trajectories",
            ids.iter().map(|id| id.as_str().into()).collect(),
        )
    }

    /// Sets `processed` on the rows of `table` with these ids.
    pub(super) fn mark_processed(&self, table: &str, ids: Vec<Value>) -> Result<()> {
        self.ensure_connection()?;
        if ids.is_empty() {
            return Ok(());
        }
        self.run(
            format!(
                "UPDATE {table} SET processed = 1 WHERE id IN ({})",
                id_placeholders(ids.len())
            ),
            ids,
        )?;
        Ok(())
    }

    /// Drops processed trajectories older than a cutoff with their verdicts and links.
    pub fn prune_processed_trajectories(&self, older_than_ms: f64) -> Result<f64> {
        const OLD: &str = "SELECT id FROM trajectories WHERE processed = 1 AND created_at < ?";
        self.ensure_connection()?;
        self.flush()?;
        let cutoff = || vec![Value::Number(older_than_ms)];
        self.transaction(|| {
            self.run(
                format!("DELETE FROM verdicts WHERE trajectory_id IN ({OLD})"),
                cutoff(),
            )?;
            self.run(
                format!("DELETE FROM trajectory_instincts WHERE trajectory_id IN ({OLD})"),
                cutoff(),
            )?;
            let gone = self.run(
                "DELETE FROM trajectories WHERE processed = 1 AND created_at < ?",
                cutoff(),
            )?;
            Ok(gone as f64)
        })
    }
}

impl TrajectoryStore for LearningStorage {
    fn get_latest_trajectory_verdict_scores(
        &self,
        trajectory_ids: Vec<String>,
    ) -> std::result::Result<Vec<(String, TrajectoryScore)>, AppError> {
        Ok(LearningStorage::get_latest_trajectory_verdict_scores(
            self,
            &trajectory_ids,
        )?)
    }

    fn get_trajectories(
        &self,
        options: TrajectoryQuery,
    ) -> std::result::Result<Vec<Trajectory>, AppError> {
        Ok(LearningStorage::get_trajectories(self, &options)?)
    }
}
