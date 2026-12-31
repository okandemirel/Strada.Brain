//! `tasks/task-checkpoint-store.ts`: one row per interrupted task in `task-checkpoints.db`, so
//! that a run stopped by its budget, a provider failure or a pause can be resumed by the user
//! who started it.
//!
//! What is `async` in the original awaits nothing: its work is done when the method is called,
//! whether or not anybody waits. So it is here: those methods do the work at the call and give
//! back a [`Ready`] future that only carries the outcome, to be awaited in any order or dropped.

use std::collections::HashMap;
use std::future::{Ready, ready};
use std::path::Path;

use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_sqlite::{Connection, Db, DbError, Handle, SqliteProfile};

pub const DEFAULT_DB_PATH: &str = "./data/task-checkpoints.db";

// Bounds of what is persisted, in UTF-16 units and entries.
const MAX_USER_MESSAGE_CHARS: i64 = 8_000;
const MAX_TOUCHED_FILES: usize = 200;
const MAX_INTENT_CHARS: i64 = 2_000;
const MAX_TASK_ID_CHARS: i64 = 256;
const MAX_CHAT_ID_CHARS: i64 = 256;
const MAX_CHANNEL_TYPE_CHARS: i64 = 64;
const MAX_CONVERSATION_ID_CHARS: i64 = 256;
const MAX_REVIEW_ID_CHARS: i64 = 128;
const DEFAULT_LIST_LIMIT: f64 = 10.0;

// The text of the statements is that of the original: the schema of a fresh file is stored as
// written here.
const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS task_checkpoints (
  task_id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  timestamp INTEGER NOT NULL,
  stage TEXT NOT NULL,
  payload TEXT NOT NULL,
  user_id TEXT
);
CREATE INDEX IF NOT EXISTS idx_checkpoints_chat_ts
  ON task_checkpoints(chat_id, timestamp DESC);
-- The composite (chat_id, user_id, timestamp) index is created in
-- migrate() AFTER the ALTER TABLE guarantees the user_id column exists.
-- Creating it here would crash startup on legacy databases (pre-v4.2.66)
-- that do not yet have the user_id column, because SQLite raises
-- \"no such column: user_id\" during index creation even with IF NOT EXISTS.
";
const ADD_USER_ID: &str = "ALTER TABLE task_checkpoints ADD COLUMN user_id TEXT";
const USER_INDEX: &str = "CREATE INDEX IF NOT EXISTS idx_checkpoints_chat_user_ts ON task_checkpoints(chat_id, user_id, timestamp DESC)";

#[derive(Clone, Copy)]
struct Statement {
    name: &'static str,
    sql: &'static str,
}

const UPSERT: Statement = Statement {
    name: "upsert",
    sql: "
        INSERT INTO task_checkpoints (task_id, chat_id, timestamp, stage, payload, user_id)
        VALUES (?, ?, ?, ?, ?, ?)
        ON CONFLICT(task_id) DO UPDATE SET
          chat_id = excluded.chat_id,
          timestamp = excluded.timestamp,
          stage = excluded.stage,
          payload = excluded.payload,
          user_id = excluded.user_id
      ",
};
const LATEST_BY_CHAT: Statement = Statement {
    name: "loadLatestByChat",
    sql: "
        SELECT * FROM task_checkpoints
        WHERE chat_id = ?
        ORDER BY timestamp DESC
        LIMIT 1
      ",
};
/// The caller's rows, and the rows written before there was a `user_id`.
const LATEST_BY_USER_OR_LEGACY: Statement = Statement {
    name: "loadLatestByChatAndUserOrLegacy",
    sql: "
        SELECT * FROM task_checkpoints
        WHERE chat_id = ? AND (user_id = ? OR user_id IS NULL)
        ORDER BY timestamp DESC
        LIMIT 1
      ",
};
/// The caller's rows only, so that one user of a shared chat cannot resume another's task.
const LATEST_BY_USER_STRICT: Statement = Statement {
    name: "loadLatestByChatAndUserStrict",
    sql: "
        SELECT * FROM task_checkpoints
        WHERE chat_id = ? AND user_id = ?
        ORDER BY timestamp DESC
        LIMIT 1
      ",
};
const BY_TASK_ID: Statement = Statement {
    name: "loadByTaskId",
    sql: "SELECT * FROM task_checkpoints WHERE task_id = ?",
};
const LIST_BY_CHAT: Statement = Statement {
    name: "listRecent",
    sql: "
        SELECT * FROM task_checkpoints
        WHERE chat_id = ?
        ORDER BY timestamp DESC
        LIMIT ?
      ",
};
const LIST_BY_USER_OR_LEGACY: Statement = Statement {
    name: "listRecentByChatAndUserOrLegacy",
    sql: "
        SELECT * FROM task_checkpoints
        WHERE chat_id = ? AND (user_id = ? OR user_id IS NULL)
        ORDER BY timestamp DESC
        LIMIT ?
      ",
};
const CLEAR: Statement = Statement {
    name: "clear",
    sql: "DELETE FROM task_checkpoints WHERE task_id = ?",
};
const CLEAR_RUN: Statement = Statement {
    name: "clearRun",
    sql: "DELETE FROM task_checkpoints WHERE task_id = ? OR substr(task_id, 1, length(?) + 1) = ? || ':'",
};

/// In the order they are prepared. Those before the first that cannot be are usable.
const STATEMENTS: [Statement; 9] = [
    UPSERT,
    LATEST_BY_CHAT,
    LATEST_BY_USER_OR_LEGACY,
    LATEST_BY_USER_STRICT,
    BY_TASK_ID,
    LIST_BY_CHAT,
    LIST_BY_USER_OR_LEGACY,
    CLEAR,
    CLEAR_RUN,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckpointStage {
    BudgetExceeded,
    ProviderFailed,
    ManualPause,
}

impl CheckpointStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BudgetExceeded => "budget_exceeded",
            Self::ProviderFailed => "provider_failed",
            Self::ManualPause => "manual_pause",
        }
    }
}

/// A `PendingTaskCheckpoint`. It is the object itself and not a struct of its fields: the stored
/// payload keeps the order in which the caller set the properties, and properties this version
/// does not know survive a load and a save.
///
/// The properties: `taskId`, `chatId`, `userId`, `channelType`, `conversationId`, `timestamp`,
/// `stage`, `lastUserMessage`, `lastToolCall` (`toolName`, `args`, `error`), `touchedFiles`,
/// `changeReviewId`, `budgetState` (`used`, `budget`) and `inferredIntent`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Checkpoint(Object);

impl Checkpoint {
    /// The required properties.
    pub fn new(
        task_id: impl Into<JsString>,
        chat_id: impl Into<JsString>,
        timestamp: f64,
        stage: CheckpointStage,
        last_user_message: impl Into<JsString>,
        touched_files: Vec<JsString>,
    ) -> Self {
        let mut object = Object::new();
        object.insert("taskId", task_id.into());
        object.insert("chatId", chat_id.into());
        object.insert("timestamp", timestamp);
        object.insert("stage", stage.as_str());
        object.insert("lastUserMessage", last_user_message.into());
        object.insert("touchedFiles", touched_files);
        Checkpoint(object)
    }

    pub fn from_object(object: Object) -> Self {
        Checkpoint(object)
    }

    pub fn as_object(&self) -> &Object {
        &self.0
    }

    pub fn into_object(self) -> Object {
        self.0
    }

    /// Sets a property, as `{ ...checkpoint, key: value }` does.
    pub fn set(&mut self, key: &str, value: impl Into<Value>) -> &mut Self {
        self.0.insert(key, value);
        self
    }

    /// A string property.
    pub fn text(&self, key: &str) -> Option<&JsString> {
        self.0.get(key).and_then(Value::as_str)
    }

    pub fn task_id(&self) -> Option<&JsString> {
        self.text("taskId")
    }

    pub fn user_id(&self) -> Option<&JsString> {
        self.text("userId")
    }

    pub fn stage(&self) -> Option<&JsString> {
        self.text("stage")
    }

    pub fn timestamp(&self) -> Option<f64> {
        self.0.get("timestamp").and_then(Value::as_number)
    }
}

/// `object[key]`: `undefined` when there is none.
fn property(object: &Object, key: &str) -> Value {
    object.get(key).cloned().unwrap_or(Value::Undefined)
}

/// `typeof value === "string" && value.length > 0`.
fn non_empty(value: Option<&Value>) -> Option<&JsString> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// The object `save` writes: the caller's, with the strings and the file list cut to size.
fn clamp(checkpoint: &Object) -> Object {
    let mut out = checkpoint.clone();
    let cut = |key: &str, max: i64| match checkpoint.get(key) {
        Some(Value::String(s)) => Some(Value::String(s.slice(0, Some(max)))),
        _ => None,
    };
    for (key, max) in [("taskId", MAX_TASK_ID_CHARS), ("chatId", MAX_CHAT_ID_CHARS)] {
        out.insert(
            key,
            cut(key, max).unwrap_or_else(|| property(checkpoint, key)),
        );
    }
    for (key, max) in [
        ("channelType", MAX_CHANNEL_TYPE_CHARS),
        ("conversationId", MAX_CONVERSATION_ID_CHARS),
    ] {
        out.insert(key, cut(key, max).unwrap_or(Value::Undefined));
    }
    out.insert(
        "lastUserMessage",
        cut("lastUserMessage", MAX_USER_MESSAGE_CHARS).unwrap_or_else(|| "".into()),
    );
    let mut files = match checkpoint.get("touchedFiles") {
        Some(Value::Array(files)) => files.clone(),
        _ => Vec::new(),
    };
    files.truncate(MAX_TOUCHED_FILES);
    out.insert("touchedFiles", Value::Array(files));
    out.insert(
        "inferredIntent",
        cut("inferredIntent", MAX_INTENT_CHARS)
            .unwrap_or_else(|| property(checkpoint, "inferredIntent")),
    );
    let review = non_empty(checkpoint.get("changeReviewId"))
        .map(|id| Value::String(id.slice(0, Some(MAX_REVIEW_ID_CHARS))));
    out.insert("changeReviewId", review.unwrap_or(Value::Undefined));
    out
}

/// A row as a checkpoint; `None` for a payload that is not a JSON object or array.
fn row_to_checkpoint(row: &Object) -> Option<Checkpoint> {
    let payload = match row.get("payload")? {
        Value::String(s) => s.to_string_lossy(),
        // A blob, which `JSON.parse` reads as the text of the buffer.
        Value::Object(buffer) => {
            let bytes: Vec<u8> = buffer
                .get("data")
                .and_then(Value::as_array)
                .unwrap_or_default()
                .iter()
                .filter_map(|b| b.as_number().map(|n| n as u8))
                .collect();
            String::from_utf8_lossy(&bytes).into_owned()
        }
        _ => return None,
    };
    let parsed = match &mut json::parse(&payload).ok()? {
        Value::Object(object) => std::mem::take(object),
        // Spread into an object, an array gives its indices.
        Value::Array(items) => std::mem::take(items)
            .into_iter()
            .enumerate()
            .map(|(i, item)| (i.to_string(), item))
            .collect(),
        _ => return None,
    };
    // The column is the source of truth for isolation; the payload's id is for a row without it.
    let user_id = non_empty(row.get("user_id"))
        .or_else(|| non_empty(parsed.get("userId")))
        .cloned();
    let stage = match parsed.get("stage") {
        None | Some(Value::Null | Value::Undefined) => property(row, "stage"),
        Some(stage) => stage.clone(),
    };
    let touched_files = match parsed.get("touchedFiles") {
        Some(files @ Value::Array(_)) => files.clone(),
        _ => Value::Array(Vec::new()),
    };
    let mut out = parsed;
    out.insert("taskId", property(row, "task_id"));
    out.insert("chatId", property(row, "chat_id"));
    out.insert("userId", user_id.map_or(Value::Undefined, Value::String));
    out.insert("timestamp", property(row, "timestamp"));
    out.insert("stage", stage);
    out.insert("touchedFiles", touched_files);
    Some(Checkpoint(out))
}

/// The schema, and the column a database from before the multi-user isolation lacks.
fn prepare_database(connection: &Connection) -> Result<(), DbError> {
    sb_sqlite::exec(connection, SCHEMA_SQL)?;
    let columns = sb_sqlite::pragma(connection, "table_info(task_checkpoints)")?;
    let has_user_id = columns.iter().any(|column| {
        column
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| *name == "user_id")
    });
    if !has_user_id {
        sb_sqlite::exec(connection, ADD_USER_ID)?;
    }
    sb_sqlite::exec(connection, USER_INDEX)?;
    Ok(())
}

pub struct TaskCheckpointStore {
    db: Db,
    path: String,
    strada_home: Option<String>,
    connection: Option<Handle>,
    /// The `statements` map of the original: each prepared statement with the connection it
    /// was prepared on. A later `initialize` that opens the file and fails leaves those it did
    /// not get to on the connection of before.
    statements: HashMap<&'static str, Handle>,
}

impl TaskCheckpointStore {
    pub fn new(db: Db, path: impl Into<String>) -> Self {
        TaskCheckpointStore {
            db,
            path: path.into(),
            strada_home: None,
            connection: None,
            statements: HashMap::new(),
        }
    }

    /// Looks for the maintenance lock here and not in the home the environment names.
    pub fn with_strada_home(mut self, home: impl Into<String>) -> Self {
        self.strada_home = Some(home.into());
        self
    }

    /// Opens the database, brings its schema up to date and prepares the statements.
    pub fn initialize(&mut self) -> Result<(), DbError> {
        let dir = sb_js::path::dirname(&self.path);
        if !dir.is_empty() && dir != "." && !Path::new(&dir).exists() {
            sb_sqlite::make_dirs(&dir)?;
        }
        let connection = self.db.open(&self.path)?;
        self.connection = Some(connection.clone());
        let home = self
            .strada_home
            .clone()
            .unwrap_or_else(sb_sqlite::current_strada_home);
        let name = self.path.clone();
        self.db.with(&connection, move |c| {
            sb_sqlite::configure_sqlite_pragmas(c, &name, SqliteProfile::Tasks, &home)?;
            prepare_database(c)
        })?;
        for statement in STATEMENTS {
            self.db
                .with(&connection, move |c| sb_sqlite::check(c, statement.sql))?;
            self.statements.insert(statement.name, connection.clone());
        }
        Ok(())
    }

    /// Closes the database. Closing twice does nothing.
    /// [`TaskCheckpointStore::close`] for a holder that shares the store, as the boot does.
    pub fn close_shared(&self) -> Result<(), DbError> {
        match &self.connection {
            Some(connection) => self.db.close(connection),
            None => Ok(()),
        }
    }

    pub fn close(&mut self) -> Result<(), DbError> {
        self.statements.clear();
        match self.connection.take() {
            Some(connection) => self.db.close(&connection),
            None => Ok(()),
        }
    }

    fn ensure_connection(&self) -> Result<(), DbError> {
        if self.connection.is_none() {
            return Err(DbError::Error(
                "TaskCheckpointStore not initialized. Call initialize() first.".to_owned(),
            ));
        }
        Ok(())
    }

    /// Runs a prepared statement on the DB thread.
    fn with_statement<R: Send + 'static>(
        &self,
        statement: Statement,
        job: impl FnOnce(&Connection, &'static str) -> Result<R, DbError> + Send + 'static,
    ) -> Result<R, DbError> {
        let connection = self
            .statements
            .get(statement.name)
            .ok_or_else(|| DbError::Error(format!("Statement not found: {}", statement.name)))?;
        self.db.with(connection, move |c| job(c, statement.sql))
    }

    fn first(
        &self,
        statement: Statement,
        params: Vec<Value>,
    ) -> Result<Option<Checkpoint>, DbError> {
        let row = self.with_statement(statement, move |c, sql| sb_sqlite::get(c, sql, &params))?;
        Ok(row.as_ref().and_then(row_to_checkpoint))
    }

    /// Writes the checkpoint, over the one of the same task if there is one. The row is there
    /// when this returns, whatever becomes of the future.
    pub fn save(&self, checkpoint: &Checkpoint) -> Ready<Result<(), DbError>> {
        ready(self.write(checkpoint))
    }

    fn write(&self, checkpoint: &Checkpoint) -> Result<(), DbError> {
        self.ensure_connection()?;
        let clamped = clamp(&checkpoint.0);
        let column = |key: &str| clamped.get(key).cloned().unwrap_or_default();
        let (task_id, chat_id) = (column("taskId"), column("chatId"));
        let (timestamp, stage) = (property(&clamped, "timestamp"), property(&clamped, "stage"));
        // NULL when there is none, so that the reads by chat alone still find the row.
        let user_id = non_empty(checkpoint.0.get("userId"))
            .map_or(Value::Null, |id| Value::String(id.clone()));
        let payload =
            json::stringify(&Value::Object(clamped)).map_err(|e| DbError::Range(e.message))?;
        let params = vec![task_id, chat_id, timestamp, stage, payload.into(), user_id];
        self.with_statement(UPSERT, move |c, sql| sb_sqlite::run(c, sql, &params))?;
        Ok(())
    }

    /// The most recent checkpoint of a chat. With a user id, only that user's and those written
    /// before there were user ids.
    pub fn load_latest(
        &self,
        chat_id: &JsString,
        user_id: Option<&JsString>,
    ) -> Ready<Result<Option<Checkpoint>, DbError>> {
        ready(self.latest(chat_id, user_id))
    }

    fn latest(
        &self,
        chat_id: &JsString,
        user_id: Option<&JsString>,
    ) -> Result<Option<Checkpoint>, DbError> {
        self.ensure_connection()?;
        let chat = Value::String(chat_id.clone());
        match user_id.filter(|id| !id.is_empty()) {
            Some(user) => self.first(
                LATEST_BY_USER_OR_LEGACY,
                vec![chat, Value::String(user.clone())],
            ),
            None => self.first(LATEST_BY_CHAT, vec![chat]),
        }
    }

    /// The most recent checkpoint that this very user wrote in this chat.
    pub fn load_latest_for_user(
        &self,
        chat_id: &JsString,
        user_id: &JsString,
    ) -> Ready<Result<Option<Checkpoint>, DbError>> {
        ready(self.latest_of_user(chat_id, user_id))
    }

    fn latest_of_user(
        &self,
        chat_id: &JsString,
        user_id: &JsString,
    ) -> Result<Option<Checkpoint>, DbError> {
        self.ensure_connection()?;
        if user_id.is_empty() {
            return Ok(None);
        }
        self.first(
            LATEST_BY_USER_STRICT,
            vec![
                Value::String(chat_id.clone()),
                Value::String(user_id.clone()),
            ],
        )
    }

    pub fn load_by_task_id(
        &self,
        task_id: &JsString,
    ) -> Ready<Result<Option<Checkpoint>, DbError>> {
        ready(self.load_by_task_id_sync(task_id))
    }

    /// For callers that are not async.
    pub fn load_by_task_id_sync(&self, task_id: &JsString) -> Result<Option<Checkpoint>, DbError> {
        self.ensure_connection()?;
        self.first(BY_TASK_ID, vec![Value::String(task_id.clone())])
    }

    pub fn clear(&self, task_id: &JsString) -> Ready<Result<(), DbError>> {
        ready(self.delete(task_id))
    }

    fn delete(&self, task_id: &JsString) -> Result<(), DbError> {
        self.ensure_connection()?;
        let params = [Value::String(task_id.clone())];
        self.with_statement(CLEAR, move |c, sql| sb_sqlite::run(c, sql, &params))?;
        Ok(())
    }

    /// Removes a task's own checkpoint and those of its supervised steps (`<taskId>:<nodeId>`).
    pub fn clear_run(&self, task_id: &JsString) -> Ready<Result<(), DbError>> {
        ready(self.delete_run(task_id))
    }

    fn delete_run(&self, task_id: &JsString) -> Result<(), DbError> {
        self.ensure_connection()?;
        let id = Value::String(task_id.clone());
        let params = [id.clone(), id.clone(), id];
        self.with_statement(CLEAR_RUN, move |c, sql| sb_sqlite::run(c, sql, &params))?;
        Ok(())
    }

    /// The newest checkpoints of a chat, ten unless `limit` says otherwise. SQLite reads the
    /// limit: a negative one is none, a fraction is a `datatype mismatch`. A row whose payload
    /// cannot be read is left out after the limit.
    pub fn list_recent(
        &self,
        chat_id: &JsString,
        limit: Option<f64>,
        user_id: Option<&JsString>,
    ) -> Ready<Result<Vec<Checkpoint>, DbError>> {
        ready(self.recent(chat_id, limit, user_id))
    }

    fn recent(
        &self,
        chat_id: &JsString,
        limit: Option<f64>,
        user_id: Option<&JsString>,
    ) -> Result<Vec<Checkpoint>, DbError> {
        self.ensure_connection()?;
        let chat = Value::String(chat_id.clone());
        let limit = Value::Number(limit.unwrap_or(DEFAULT_LIST_LIMIT));
        let (statement, params) = match user_id.filter(|id| !id.is_empty()) {
            Some(user) => (
                LIST_BY_USER_OR_LEGACY,
                vec![chat, Value::String(user.clone()), limit],
            ),
            None => (LIST_BY_CHAT, vec![chat, limit]),
        };
        let rows = self.with_statement(statement, move |c, sql| sb_sqlite::all(c, sql, &params))?;
        Ok(rows.iter().filter_map(row_to_checkpoint).collect())
    }
}
