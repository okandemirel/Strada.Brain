//! `memory/unified/task-execution-store.ts`.

use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::redact_secrets;
use sb_log::secret_patterns::redact_secrets_js;
use sb_sqlite::{Db, DbError, Handle};

use super::StoreError;

/// What is kept for one scope. The lists are the stored JSON.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskExecutionMemory {
    pub scope_key: String,
    pub session_summary: Option<String>,
    pub open_items: Value,
    pub topics: Value,
    pub branch_summary: Option<String>,
    pub verifier_summary: Option<String>,
    pub learned_insights: Value,
    pub updated_at: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskExecutionSnapshot {
    pub branch_summary: Option<String>,
    pub verifier_summary: Option<String>,
    pub learned_insights: Option<Vec<JsString>>,
}

const TASK_EXECUTION_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS task_execution_memory (
  scope_key         TEXT PRIMARY KEY,
  session_summary   TEXT,
  open_items        TEXT DEFAULT '[]',
  topics            TEXT DEFAULT '[]',
  branch_summary    TEXT,
  verifier_summary  TEXT,
  learned_insights  TEXT DEFAULT '[]',
  updated_at        INTEGER NOT NULL
);
";

const GET: &str = "SELECT * FROM task_execution_memory WHERE scope_key = ?";

// The original names its parameters; here they are numbered, in the order of the first use.
const UPSERT: &str = "
      INSERT INTO task_execution_memory (
        scope_key, session_summary, open_items, topics,
        branch_summary, verifier_summary, learned_insights, updated_at
      ) VALUES (
        ?1, ?2, COALESCE(?3, '[]'), COALESCE(?4, '[]'),
        ?5, ?6, COALESCE(?7, '[]'), ?8
      )
      ON CONFLICT(scope_key) DO UPDATE SET
        session_summary  = COALESCE(?2, task_execution_memory.session_summary),
        open_items       = COALESCE(?3, task_execution_memory.open_items),
        topics           = COALESCE(?4, task_execution_memory.topics),
        branch_summary   = COALESCE(?5, task_execution_memory.branch_summary),
        verifier_summary = COALESCE(?6, task_execution_memory.verifier_summary),
        learned_insights = COALESCE(?7, task_execution_memory.learned_insights),
        updated_at       = ?8
    ";

fn text(row: &Object, column: &str) -> Option<String> {
    row.get(column)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
}

/// `JSON.parse` of a column.
fn parsed(row: &Object, column: &str) -> Result<Value, StoreError> {
    match row.get(column) {
        Some(Value::String(s)) => Ok(json::parse_js(s)?),
        Some(other) => Ok(other.clone()),
        None => Ok(Value::Undefined),
    }
}

fn row_to_memory(row: &Object) -> Result<TaskExecutionMemory, StoreError> {
    Ok(TaskExecutionMemory {
        scope_key: text(row, "scope_key").unwrap_or_default(),
        session_summary: text(row, "session_summary"),
        open_items: parsed(row, "open_items")?,
        topics: parsed(row, "topics")?,
        branch_summary: text(row, "branch_summary"),
        verifier_summary: text(row, "verifier_summary"),
        learned_insights: parsed(row, "learned_insights")?,
        updated_at: row
            .get("updated_at")
            .and_then(Value::as_number)
            .unwrap_or(f64::NAN),
    })
}

fn redacted(text: &str) -> Result<Value, StoreError> {
    Ok(Value::from(redact_secrets(text)?))
}

/// The redacted texts, as the JSON a column holds.
fn redacted_list(items: &[JsString]) -> Result<Value, StoreError> {
    let items = items
        .iter()
        .map(|item| Ok(Value::String(redact_secrets_js(item)?)))
        .collect::<Result<Vec<_>, StoreError>>()?;
    Ok(Value::from(json::stringify(&Value::Array(items))?))
}

pub struct TaskExecutionStore {
    db: Db,
    handle: Handle,
}

impl TaskExecutionStore {
    pub fn new(db: Db, handle: Handle) -> Result<Self, StoreError> {
        db.with(&handle, |c| {
            sb_sqlite::exec(c, TASK_EXECUTION_SCHEMA)?;
            sb_sqlite::check(c, GET)?;
            sb_sqlite::check(c, UPSERT)
        })?;
        Ok(TaskExecutionStore { db, handle })
    }

    pub fn get_memory(&self, scope_key: &str) -> Result<Option<TaskExecutionMemory>, StoreError> {
        let params = [Value::from(scope_key)];
        let row = self
            .db
            .with(&self.handle, move |c| sb_sqlite::get(c, GET, &params))?;
        row.as_ref().map(row_to_memory).transpose()
    }

    fn upsert(&self, params: [Value; 8]) -> Result<(), DbError> {
        self.db.with(&self.handle, move |c| {
            sb_sqlite::run(c, UPSERT, &params).map(drop)
        })
    }

    /// The row after a write.
    fn written(&self, scope_key: &str) -> Result<TaskExecutionMemory, StoreError> {
        self.get_memory(scope_key)?
            .ok_or_else(|| StoreError::Db(DbError::Error("the written row is gone".to_owned())))
    }

    pub fn update_session_summary(
        &self,
        scope_key: &str,
        summary: &str,
        open_items: &[JsString],
        topics: &[JsString],
    ) -> Result<TaskExecutionMemory, StoreError> {
        let now = sb_rt::date_now();
        // Summaries quote the conversation and are read back into prompts: stored redacted.
        self.upsert([
            Value::from(scope_key),
            redacted(summary)?,
            redacted_list(open_items)?,
            redacted_list(topics)?,
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Number(now),
        ])?;
        self.written(scope_key)
    }

    pub fn update_execution_snapshot(
        &self,
        scope_key: &str,
        snapshot: &TaskExecutionSnapshot,
    ) -> Result<TaskExecutionMemory, StoreError> {
        let now = sb_rt::date_now();
        let optional = |text: &Option<String>| -> Result<Value, StoreError> {
            text.as_deref().map_or(Ok(Value::Null), redacted)
        };
        self.upsert([
            Value::from(scope_key),
            Value::Null,
            Value::Null,
            Value::Null,
            optional(&snapshot.branch_summary)?,
            optional(&snapshot.verifier_summary)?,
            match &snapshot.learned_insights {
                Some(items) => redacted_list(items)?,
                None => Value::Null,
            },
            Value::Number(now),
        ])?;
        self.written(scope_key)
    }
}
