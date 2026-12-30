//! `agents/multi/delegation/delegation-log.ts`: the SQLite audit log of delegations.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::date_now;
use sb_sqlite::{Db, DbError, Handle};

const DELEGATION_LOG_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS delegation_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  parent_agent_id TEXT NOT NULL,
  sub_agent_id TEXT NOT NULL,
  type TEXT NOT NULL,
  model TEXT NOT NULL,
  tier TEXT NOT NULL,
  depth INTEGER NOT NULL DEFAULT 0,
  duration_ms INTEGER,
  cost_usd REAL,
  status TEXT NOT NULL DEFAULT 'running',
  result_summary TEXT,
  escalated_from TEXT,
  started_at INTEGER NOT NULL,
  completed_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_delegation_parent ON delegation_log(parent_agent_id);
CREATE INDEX IF NOT EXISTS idx_delegation_type ON delegation_log(type);
CREATE INDEX IF NOT EXISTS idx_delegation_status ON delegation_log(status);
";

const INSERT: &str = "INSERT INTO delegation_log (parent_agent_id, sub_agent_id, type, model, tier, depth, status, started_at)
         VALUES (?, ?, ?, ?, ?, ?, 'running', ?)";
// Every terminal write is guarded on status = 'running'.
const COMPLETE: &str = "UPDATE delegation_log
         SET status = ?, duration_ms = ?, cost_usd = ?, result_summary = ?, escalated_from = ?, completed_at = ?
         WHERE id = ? AND status = 'running'";
const FAIL: &str = "UPDATE delegation_log
         SET status = 'failed', result_summary = ?, escalated_from = ?, completed_at = ?
         WHERE id = ? AND status = 'running'";
const TIMEOUT: &str =
    "UPDATE delegation_log SET status = 'timeout', duration_ms = ?, cost_usd = ?, completed_at = ?
         WHERE id = ? AND status = 'running'";
const CANCEL: &str = "UPDATE delegation_log SET status = 'cancelled', completed_at = ? WHERE id = ? AND status = 'running'";
const HISTORY: &str = "SELECT * FROM delegation_log ORDER BY started_at DESC LIMIT ?";
const RECENT_BY_TYPE: &str = "SELECT * FROM delegation_log WHERE type = ? AND status != 'running' ORDER BY started_at DESC LIMIT ?";
const TYPE_STATS: &str = "SELECT
         type,
         COUNT(*) AS count,
         AVG(duration_ms) AS avg_duration_ms,
         AVG(cost_usd) AS avg_cost_usd,
         SUM(CASE WHEN status = 'completed' THEN 1 ELSE 0 END) AS success_count
       FROM delegation_log
       GROUP BY type";
const TIER_STATS: &str =
    "SELECT type, tier, COUNT(*) AS count FROM delegation_log GROUP BY type, tier";

/// A single delegation log entry.
#[derive(Clone, Debug, PartialEq)]
pub struct DelegationLogEntry {
    pub id: f64,
    pub parent_agent_id: String,
    pub sub_agent_id: String,
    pub r#type: String,
    pub model: String,
    pub tier: String,
    pub depth: f64,
    pub duration_ms: Option<f64>,
    pub cost_usd: Option<f64>,
    pub status: String,
    pub result_summary: Option<JsString>,
    pub escalated_from: Option<String>,
    pub started_at: f64,
    pub completed_at: Option<f64>,
}

/// Aggregate statistics for a delegation type.
#[derive(Clone, Debug)]
pub struct DelegationStats {
    pub r#type: String,
    pub count: f64,
    pub avg_duration_ms: f64,
    pub avg_cost_usd: f64,
    pub success_rate: f64,
    /// Tier name to count, in the order of a JavaScript object.
    pub tier_breakdown: Object,
}

/// What `start` records.
#[derive(Clone, Debug, Default)]
pub struct DelegationStart {
    pub parent_agent_id: String,
    pub sub_agent_id: String,
    pub r#type: String,
    pub model: String,
    pub tier: String,
    pub depth: f64,
}

/// What `complete` records.
#[derive(Clone, Debug, Default)]
pub struct DelegationCompletion {
    pub duration_ms: f64,
    pub cost_usd: f64,
    pub result_summary: JsString,
    pub escalated_from: Option<String>,
    /// "completed" (also when unset) or "blocked".
    pub status: Option<&'static str>,
}

pub struct DelegationLog {
    db: Db,
    handle: Handle,
}

fn or_null<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

fn text(row: &Object, key: &str) -> JsString {
    match row.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => sb_js::number::number_to_string(*n).into(),
        _ => JsString::default(),
    }
}

fn string(row: &Object, key: &str) -> String {
    text(row, key).to_string_lossy()
}

fn number(row: &Object, key: &str) -> f64 {
    row.get(key).and_then(Value::as_number).unwrap_or(0.0)
}

fn optional_number(row: &Object, key: &str) -> Option<f64> {
    row.get(key).and_then(Value::as_number)
}

fn optional_text(row: &Object, key: &str) -> Option<JsString> {
    (!matches!(row.get(key), None | Some(Value::Null))).then(|| text(row, key))
}

fn row_to_entry(row: &Object) -> DelegationLogEntry {
    DelegationLogEntry {
        id: number(row, "id"),
        parent_agent_id: string(row, "parent_agent_id"),
        sub_agent_id: string(row, "sub_agent_id"),
        r#type: string(row, "type"),
        model: string(row, "model"),
        tier: string(row, "tier"),
        depth: number(row, "depth"),
        duration_ms: optional_number(row, "duration_ms"),
        cost_usd: optional_number(row, "cost_usd"),
        status: string(row, "status"),
        result_summary: optional_text(row, "result_summary"),
        escalated_from: optional_text(row, "escalated_from").map(|s| s.to_string_lossy()),
        started_at: number(row, "started_at"),
        completed_at: optional_number(row, "completed_at"),
    }
}

impl DelegationLog {
    pub fn new(db: Db, handle: Handle) -> Result<Rc<Self>, AppError> {
        let log = DelegationLog { db, handle };
        log.with(|c| {
            sb_sqlite::exec(c, DELEGATION_LOG_SCHEMA)?;
            for sql in [
                INSERT,
                COMPLETE,
                FAIL,
                TIMEOUT,
                CANCEL,
                HISTORY,
                RECENT_BY_TYPE,
            ] {
                sb_sqlite::check(c, sql)?;
            }
            Ok(())
        })?;
        Ok(Rc::new(log))
    }

    fn with<R: Send + 'static>(
        &self,
        job: impl FnOnce(&sb_sqlite::Connection) -> Result<R, DbError> + Send + 'static,
    ) -> Result<R, AppError> {
        self.db.with(&self.handle, job).map_err(app_error)
    }

    fn run(&self, sql: &'static str, params: Vec<Value>) -> Result<(), AppError> {
        self.with(move |c| sb_sqlite::run(c, sql, &params).map(|_| ()))
    }

    fn all(&self, sql: &'static str, params: Vec<Value>) -> Result<Vec<Object>, AppError> {
        self.with(move |c| sb_sqlite::all(c, sql, &params))
    }

    /// Records a new delegation start and returns the log id.
    pub fn start(&self, entry: &DelegationStart) -> Result<f64, AppError> {
        let params: Vec<Value> = vec![
            entry.parent_agent_id.as_str().into(),
            entry.sub_agent_id.as_str().into(),
            entry.r#type.as_str().into(),
            entry.model.as_str().into(),
            entry.tier.as_str().into(),
            entry.depth.into(),
            date_now().into(),
        ];
        self.with(move |c| {
            sb_sqlite::run(c, INSERT, &params)?;
            Ok(c.last_insert_rowid() as f64)
        })
    }

    /// Marks a delegation as finished with results.
    pub fn complete(&self, id: f64, result: &DelegationCompletion) -> Result<(), AppError> {
        self.run(
            COMPLETE,
            vec![
                result.status.unwrap_or("completed").into(),
                result.duration_ms.into(),
                result.cost_usd.into(),
                result.result_summary.clone().into(),
                or_null(result.escalated_from.as_deref()),
                date_now().into(),
                id.into(),
            ],
        )
    }

    pub fn fail(
        &self,
        id: f64,
        reason: &str,
        escalated_from: Option<&str>,
    ) -> Result<(), AppError> {
        self.run(
            FAIL,
            vec![
                reason.into(),
                or_null(escalated_from),
                date_now().into(),
                id.into(),
            ],
        )
    }

    pub fn timeout(
        &self,
        id: f64,
        duration_ms: Option<f64>,
        cost_usd: Option<f64>,
    ) -> Result<(), AppError> {
        self.run(
            TIMEOUT,
            vec![
                or_null(duration_ms),
                or_null(cost_usd),
                date_now().into(),
                id.into(),
            ],
        )
    }

    pub fn cancel(&self, id: f64) -> Result<(), AppError> {
        self.run(CANCEL, vec![date_now().into(), id.into()])
    }

    /// History ordered by `started_at`, newest first. The original's default limit is 50.
    pub fn get_history(&self, limit: Option<f64>) -> Result<Vec<DelegationLogEntry>, AppError> {
        let rows = self.all(HISTORY, vec![limit.unwrap_or(50.0).into()])?;
        Ok(rows.iter().map(row_to_entry).collect())
    }

    /// The newest settled delegations of one type: the budget resolver's evidence. The
    /// original's default limit is 10.
    pub fn get_recent_by_type(
        &self,
        r#type: &str,
        limit: Option<f64>,
    ) -> Result<Vec<DelegationLogEntry>, AppError> {
        let rows = self.all(
            RECENT_BY_TYPE,
            vec![r#type.into(), limit.unwrap_or(10.0).into()],
        )?;
        Ok(rows.iter().map(row_to_entry).collect())
    }

    /// Aggregate statistics grouped by delegation type.
    pub fn get_stats(&self) -> Result<Vec<DelegationStats>, AppError> {
        let type_rows = self.all(TYPE_STATS, Vec::new())?;
        if type_rows.is_empty() {
            return Ok(Vec::new());
        }
        let tier_rows = self.all(TIER_STATS, Vec::new())?;
        let mut tiers: hashlink::LinkedHashMap<JsString, Object> = hashlink::LinkedHashMap::new();
        for row in &tier_rows {
            let breakdown = tiers.entry(text(row, "type")).or_insert_with(Object::new);
            let tier = text(row, "tier");
            // Assigning a number to `__proto__` does nothing.
            if tier != "__proto__" {
                breakdown.insert(tier, number(row, "count"));
            }
        }
        Ok(type_rows
            .iter()
            .map(|row| {
                let count = number(row, "count");
                DelegationStats {
                    r#type: string(row, "type"),
                    count,
                    avg_duration_ms: number(row, "avg_duration_ms"),
                    avg_cost_usd: number(row, "avg_cost_usd"),
                    success_rate: if count > 0.0 {
                        number(row, "success_count") / count
                    } else {
                        0.0
                    },
                    tier_breakdown: tiers.get(&text(row, "type")).cloned().unwrap_or_default(),
                }
            })
            .collect())
    }
}

/// A database failure as the callers above see it.
pub(crate) fn app_error(error: DbError) -> AppError {
    let mut out = AppError::new(error.to_string());
    out.name = error.name().to_owned();
    out.code = error.code().map(str::to_owned);
    out
}
