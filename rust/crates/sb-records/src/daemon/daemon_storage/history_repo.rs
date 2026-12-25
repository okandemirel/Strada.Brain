//! Trigger fire history and the append-only project history with its permission gate.

use sb_contracts::daemon::reporting::notification_types::{
    TriggerFireHistoryEntry, TriggerFireResult,
};
use sb_js::json::{Object, Value};
use sb_sqlite::DbError;

use super::{
    DaemonStorage, DaemonStorageError, Result, number, optional_number, optional_text, or_null,
    text,
};
use crate::host::date_now;

const INSERT_FIRE: &str =
    "INSERT INTO trigger_fire_history (trigger_name, result, duration_ms, task_id, timestamp)
       VALUES (?, ?, ?, ?, ?)";
const GET_FIRE: &str =
    "SELECT * FROM trigger_fire_history WHERE trigger_name = ? ORDER BY timestamp DESC LIMIT ?";
const PRUNE_FIRE_BY_AGE: &str = "DELETE FROM trigger_fire_history WHERE timestamp < ?";
const INSERT_PROJECT: &str = "INSERT INTO project_history
         (id, kind, project_id, owner_scope, owner_user_id, owner_profile_id, shared_with,
          campaign_revision, commit_sha, summary, payload, recorded_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";
const HIGH_WATER: &str = "SELECT MAX(recorded_at) AS high FROM project_history";

/// Prepared by `initialize`.
pub(super) const FIRE_STATEMENTS: [(&str, &str); 3] = [
    ("insertFireHistory", INSERT_FIRE),
    ("getFireHistory", GET_FIRE),
    ("pruneFireHistoryByAge", PRUNE_FIRE_BY_AGE),
];
pub(super) const PROJECT_STATEMENTS: [(&str, &str); 2] = [
    ("insertProjectHistory", INSERT_PROJECT),
    ("projectHistoryHighWater", HIGH_WATER),
];

#[derive(Clone, Debug)]
pub struct TriggerFireInsert {
    pub trigger_name: String,
    pub result: TriggerFireResult,
    pub duration_ms: Option<f64>,
    pub task_id: Option<String>,
    pub timestamp: f64,
}

/// One project-history row as stored. The domain type and its rules are in
/// `history::project_history`; this layer persists and gates.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectHistoryRow {
    pub id: String,
    pub kind: String,
    pub project_id: String,
    pub owner_scope: Option<String>,
    pub owner_user_id: Option<String>,
    pub owner_profile_id: Option<String>,
    pub shared_with: Option<String>,
    pub campaign_revision: Option<String>,
    pub commit_sha: Option<String>,
    pub summary: String,
    pub payload: String,
    pub recorded_at: f64,
}

/// Read filter. With a viewer the caller sees 'shared' rows and 'user' rows attributed to or
/// shared with that identity; without one only 'shared' rows.
#[derive(Clone, Debug, Default)]
pub struct ProjectHistoryQuery {
    pub viewer: Option<String>,
    pub project_id: Option<String>,
    pub kinds: Option<Vec<String>>,
    pub limit: Option<f64>,
}

/// The permission gate, in SQL, appended to a WHERE clause before any ORDER BY or LIMIT.
fn project_history_visibility(viewer: Option<&str>) -> (&'static str, Vec<Value>) {
    let id = viewer.map(sb_js::trim).filter(|id| !id.is_empty());
    let Some(id) = id else {
        return (
            " AND COALESCE(owner_scope, 'unknown') = 'shared'",
            Vec::new(),
        );
    };
    (
        " AND (COALESCE(owner_scope, 'unknown') = 'shared' OR (COALESCE(owner_scope, 'unknown') = 'user' AND (owner_user_id = ? OR owner_profile_id = ? OR instr(',' || COALESCE(shared_with, '') || ',', ',' || ? || ',') > 0)))",
        vec![id.into(), id.into(), id.into()],
    )
}

fn row_to_project_history(row: &Object) -> ProjectHistoryRow {
    ProjectHistoryRow {
        id: text(row, "id"),
        kind: text(row, "kind"),
        project_id: text(row, "project_id"),
        owner_scope: optional_text(row, "owner_scope"),
        owner_user_id: optional_text(row, "owner_user_id"),
        owner_profile_id: optional_text(row, "owner_profile_id"),
        shared_with: optional_text(row, "shared_with"),
        campaign_revision: optional_text(row, "campaign_revision"),
        commit_sha: optional_text(row, "commit_sha"),
        summary: text(row, "summary"),
        payload: text(row, "payload"),
        recorded_at: number(row, "recorded_at"),
    }
}

fn row_to_trigger_fire_history(row: &Object) -> TriggerFireHistoryEntry {
    TriggerFireHistoryEntry {
        id: number(row, "id"),
        trigger_name: text(row, "trigger_name"),
        // A result the daemon does not write reads as a failure.
        result: TriggerFireResult::parse(&text(row, "result"))
            .unwrap_or(TriggerFireResult::Failure),
        duration_ms: optional_number(row, "duration_ms"),
        task_id: optional_text(row, "task_id"),
        timestamp: number(row, "timestamp"),
    }
}

impl DaemonStorage {
    pub fn insert_trigger_fire_history(&self, entry: &TriggerFireInsert) -> Result<()> {
        self.open_connection()?;
        let statement = self.statement("insertFireHistory", "run")?;
        let params = vec![
            entry.trigger_name.as_str().into(),
            entry.result.as_str().into(),
            or_null(entry.duration_ms),
            or_null(entry.task_id.as_deref()),
            entry.timestamp.into(),
        ];
        self.run_on(&statement, INSERT_FIRE, params)?;
        Ok(())
    }

    /// Newest first.
    pub fn get_trigger_fire_history(
        &self,
        trigger_name: &str,
        limit: f64,
    ) -> Result<Vec<TriggerFireHistoryEntry>> {
        self.open_connection()?;
        let statement = self.statement("getFireHistory", "all")?;
        let rows = self.all_on(
            &statement,
            GET_FIRE,
            vec![trigger_name.into(), limit.into()],
        )?;
        Ok(rows.iter().map(row_to_trigger_fire_history).collect())
    }

    /// Deletes the entries of every trigger older than `retention_ms`; returns how many.
    pub fn prune_trigger_fire_history_by_age(&self, retention_ms: f64) -> Result<f64> {
        self.open_connection()?;
        let cutoff = date_now() - retention_ms;
        let statement = self.statement("pruneFireHistoryByAge", "run")?;
        let changes = self.run_on(&statement, PRUNE_FIRE_BY_AGE, vec![cutoff.into()])?;
        Ok(changes as f64)
    }

    /// Appends one row. A second row with the same id is an error, never an overwrite.
    pub fn insert_project_history_row(&self, row: &ProjectHistoryRow) -> Result<()> {
        self.open_connection()?;
        let written = self.statement("insertProjectHistory", "run").and_then(|s| {
            let params = vec![
                row.id.as_str().into(),
                row.kind.as_str().into(),
                row.project_id.as_str().into(),
                row.owner_scope.as_deref().unwrap_or("unknown").into(),
                or_null(row.owner_user_id.as_deref()),
                or_null(row.owner_profile_id.as_deref()),
                or_null(row.shared_with.as_deref()),
                or_null(row.campaign_revision.as_deref()),
                or_null(row.commit_sha.as_deref()),
                row.summary.as_str().into(),
                row.payload.as_str().into(),
                row.recorded_at.into(),
            ];
            self.run_on(&s, INSERT_PROJECT, params)
        });
        match written {
            Ok(_) => Ok(()),
            Err(e)
                if e.to_string()
                    .contains("UNIQUE constraint failed: project_history.id") =>
            {
                Err(DaemonStorageError::Db(DbError::Error(format!(
                    "Project history event {} is already recorded (history is append-only)",
                    row.id
                ))))
            }
            Err(e) => Err(e),
        }
    }

    /// The newest `recorded_at` in the table, or 0.
    pub fn get_project_history_high_water_mark(&self) -> Result<f64> {
        self.open_connection()?;
        let statement = self.statement("projectHistoryHighWater", "get")?;
        let row = self.get_on(&statement, HIGH_WATER, Vec::new())?;
        Ok(row.map_or(0.0, |row| number(&row, "high")))
    }

    /// One row the viewer is allowed to see.
    pub fn get_project_history_row(
        &self,
        id: &str,
        viewer: Option<&str>,
    ) -> Result<Option<ProjectHistoryRow>> {
        let connection = self.open_connection()?;
        let (gate, mut params) = project_history_visibility(viewer);
        params.insert(0, id.into());
        let sql = format!("SELECT * FROM project_history WHERE id = ?{gate}");
        let row = self.with(&connection, move |c| sb_sqlite::get(c, &sql, &params))?;
        Ok(row.as_ref().map(row_to_project_history))
    }

    /// The newest rows the viewer is allowed to see, newest first.
    pub fn list_project_history_rows(
        &self,
        query: &ProjectHistoryQuery,
    ) -> Result<Vec<ProjectHistoryRow>> {
        let connection = self.open_connection()?;
        let (gate, gate_params) = project_history_visibility(query.viewer.as_deref());
        let mut sql = "SELECT * FROM project_history WHERE 1=1".to_owned();
        let mut params: Vec<Value> = Vec::new();
        if let Some(project) = query.project_id.as_deref().filter(|p| !p.is_empty()) {
            sql.push_str(" AND project_id = ?");
            params.push(project.into());
        }
        if let Some(kinds) = query.kinds.as_ref().filter(|k| !k.is_empty()) {
            let marks = vec!["?"; kinds.len()].join(",");
            sql.push_str(&format!(" AND kind IN ({marks})"));
            params.extend(kinds.iter().map(|k| Value::from(k.as_str())));
        }
        // The gate goes in before the ordering and the limit.
        sql.push_str(gate);
        params.extend(gate_params);
        sql.push_str(" ORDER BY recorded_at DESC, rowid DESC");
        if let Some(limit) = query.limit {
            sql.push_str(" LIMIT ?");
            params.push(limit.into());
        }
        let rows = self.with(&connection, move |c| sb_sqlite::all(c, &sql, &params))?;
        Ok(rows.iter().map(row_to_project_history).collect())
    }
}
