//! `dashboard/canvas-storage.ts`: one canvas (shapes and viewport) to a session, in SQLite.
//!
//! The row's members are [`Value`]s: a `PUT` body may hold any type for some of them, and a
//! column gives back what was stored.

use std::fmt;

use sb_js::json::{Object, Value};
use sb_sqlite::{Connection, Db, DbError, Handle};

/// The version a write is allowed to assume it is replacing: none. `None` is no precondition
/// at all, a positive number "I am replacing exactly this version".
pub const CANVAS_VERSION_ABSENT: f64 = 0.0;

/// A canvas as it is read.
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasState {
    pub id: Value,
    pub session_id: Value,
    pub user_id: Option<Value>,
    pub project_fingerprint: Option<Value>,
    /// JSON array of shape objects.
    pub shapes: Value,
    /// JSON array of connections between shapes.
    pub connections: Value,
    /// JSON `{ x, y, zoom }`.
    pub viewport: Option<Value>,
    pub version: Value,
    pub created_at: Value,
    pub updated_at: Value,
}

impl CanvasState {
    /// The object `getBySession` gives, as `JSON.stringify` sees it.
    pub fn to_object(&self) -> Object {
        let mut out = Object::new();
        out.insert("id", self.id.clone());
        out.insert("sessionId", self.session_id.clone());
        if let Some(user_id) = &self.user_id {
            out.insert("userId", user_id.clone());
        }
        if let Some(fingerprint) = &self.project_fingerprint {
            out.insert("projectFingerprint", fingerprint.clone());
        }
        out.insert("shapes", self.shapes.clone());
        out.insert("connections", self.connections.clone());
        if let Some(viewport) = &self.viewport {
            out.insert("viewport", viewport.clone());
        }
        out.insert("version", self.version.clone());
        out.insert("createdAt", self.created_at.clone());
        out.insert("updatedAt", self.updated_at.clone());
        out
    }

    fn from_row(row: &Object) -> Self {
        let column = |name: &str| row.get(name).cloned().unwrap_or(Value::Null);
        let present = |name: &str| row.get(name).filter(|v| **v != Value::Null).cloned();
        Self {
            id: column("id"),
            session_id: column("session_id"),
            user_id: present("user_id"),
            project_fingerprint: present("project_fingerprint"),
            shapes: column("shapes"),
            connections: present("connections").unwrap_or_else(|| "[]".into()),
            viewport: present("viewport"),
            version: column("version"),
            created_at: column("created_at"),
            updated_at: column("updated_at"),
        }
    }
}

/// What a save is given. `None` and `Value::Null` are both SQL `NULL`.
#[derive(Clone, Debug)]
pub struct CanvasSave {
    pub id: Value,
    pub session_id: String,
    pub user_id: Option<String>,
    pub project_fingerprint: Option<Value>,
    pub shapes: String,
    pub connections: String,
    pub viewport: Option<Value>,
    pub version: Option<f64>,
    pub created_at: Value,
    pub updated_at: f64,
}

/// Why a save was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasConflict {
    VersionConflict,
    AlreadyExists,
}

/// What a save did: the version of THIS write, read back in its own statement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CanvasSaveOutcome {
    Ok(f64),
    Refused(CanvasConflict),
}

const COLUMNS: &str = "id, session_id, user_id, project_fingerprint, shapes, connections, viewport, version, created_at, updated_at";

// The original names its parameters; here they are numbered in the order of `params`.
const INSERT: &str = "
      INSERT INTO canvas_states (id, session_id, user_id, project_fingerprint, shapes, connections, viewport, version, created_at, updated_at)
      VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?9)
      ON CONFLICT(id) DO NOTHING
      RETURNING version
    ";
const UPSERT: &str = "
      INSERT INTO canvas_states (id, session_id, user_id, project_fingerprint, shapes, connections, viewport, version, created_at, updated_at)
      VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?9)
      ON CONFLICT(id) DO UPDATE SET
        shapes = ?5,
        connections = ?6,
        viewport = ?7,
        user_id = ?3,
        project_fingerprint = ?4,
        version = version + 1,
        updated_at = ?9
      RETURNING version
    ";
const UPSERT_VERSIONED: &str = "
      UPDATE canvas_states SET
        shapes = ?4,
        connections = ?5,
        viewport = ?6,
        user_id = ?2,
        project_fingerprint = ?3,
        version = version + 1,
        updated_at = ?7
      WHERE id = ?1 AND version = ?8
      RETURNING version
    ";
const DELETE: &str = "DELETE FROM canvas_states WHERE session_id = ?";

fn by_session() -> String {
    format!("SELECT {COLUMNS} FROM canvas_states WHERE session_id = ?")
}

fn by_project() -> String {
    format!(
        "SELECT {COLUMNS} FROM canvas_states WHERE project_fingerprint = ? ORDER BY updated_at DESC LIMIT 100"
    )
}

const VERSION_BY_SESSION: &str = "SELECT id, version FROM canvas_states WHERE session_id = ?";

/// The bytes of a column that held a blob: the only object a row gives back.
pub(super) fn blob_bytes(value: &Value) -> Option<Vec<u8>> {
    let data = value.as_object()?.get("data")?.as_array()?;
    let bytes = data.iter().filter_map(Value::as_number);
    Some(bytes.map(|byte| byte as u8).collect())
}

/// `sql` for a row whose `id`, its `?1`, may be a blob. A blob is no value to bind here, so it
/// is written into the statement and nothing is bound in its place.
fn by_id(sql: &str, id: &Value) -> (String, Value) {
    let Some(bytes) = blob_bytes(id) else {
        return (sql.to_owned(), id.clone());
    };
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    (sql.replace("?1", &format!("x'{hex}'")), Value::Null)
}

/// better-sqlite3 binds numbers, strings and null; the rest it refuses.
fn bindable(value: Value) -> Result<Value, DbError> {
    match value {
        Value::Null | Value::Number(_) | Value::String(_) => Ok(value),
        _ => Err(DbError::Type(
            "SQLite3 can only bind numbers, strings, bigints, buffers, and null".to_owned(),
        )),
    }
}

fn optional(value: Option<&Value>) -> Value {
    match value {
        Some(Value::Undefined) | None => Value::Null,
        Some(value) => value.clone(),
    }
}

/// The values of `INSERT` and `UPSERT`.
fn all_params(state: &CanvasSave, id: Value) -> Result<Vec<Value>, DbError> {
    [
        id,
        state.session_id.clone().into(),
        state.user_id.clone().map_or(Value::Null, Value::from),
        optional(state.project_fingerprint.as_ref()),
        state.shapes.clone().into(),
        state.connections.clone().into(),
        optional(state.viewport.as_ref()),
        state.created_at.clone(),
        Value::Number(state.updated_at),
    ]
    .into_iter()
    .map(bindable)
    .collect()
}

/// The version of the row written, if one was. One that is NULL is NaN, which JSON writes as
/// `null` too.
fn written_version(row: Option<Object>) -> Option<f64> {
    row.map(|row| {
        let version = row.get("version").and_then(Value::as_number);
        version.unwrap_or(f64::NAN)
    })
}

fn save_in_transaction(c: &Connection, state: &CanvasSave) -> Result<CanvasSaveOutcome, DbError> {
    use CanvasConflict::{AlreadyExists, VersionConflict};
    use CanvasSaveOutcome::Refused;
    let session = [Value::from(state.session_id.clone())];
    let exists = || sb_sqlite::get(c, VERSION_BY_SESSION, &session).map(|row| row.is_some());
    let insert = || -> Result<Option<f64>, DbError> {
        let (sql, id) = by_id(INSERT, &state.id);
        Ok(written_version(sb_sqlite::get(
            c,
            &sql,
            &all_params(state, id)?,
        )?))
    };

    // "There is no canvas yet": create, or tell the caller someone else did.
    if state.version == Some(CANVAS_VERSION_ABSENT) {
        if exists()? {
            return Ok(Refused(AlreadyExists));
        }
        return Ok(insert()?.map_or(Refused(AlreadyExists), CanvasSaveOutcome::Ok));
    }

    // "I am replacing exactly this version."
    if let Some(version) = state.version {
        let (sql, id) = by_id(UPSERT_VERSIONED, &state.id);
        let params = [
            id,
            state.user_id.clone().map_or(Value::Null, Value::from),
            optional(state.project_fingerprint.as_ref()),
            state.shapes.clone().into(),
            state.connections.clone().into(),
            optional(state.viewport.as_ref()),
            Value::Number(state.updated_at),
            Value::Number(version),
        ]
        .into_iter()
        .map(bindable)
        .collect::<Result<Vec<_>, _>>()?;
        if let Some(version) = written_version(sb_sqlite::get(c, &sql, &params)?) {
            return Ok(CanvasSaveOutcome::Ok(version));
        }
        // Another writer moved the version on, or the row this client held one for is gone.
        if exists()? {
            return Ok(Refused(VersionConflict));
        }
        return Ok(insert()?.map_or(Refused(VersionConflict), CanvasSaveOutcome::Ok));
    }

    // No precondition: unconditional upsert.
    let (sql, id) = by_id(UPSERT, &state.id);
    let written = written_version(sb_sqlite::get(c, &sql, &all_params(state, id)?)?);
    Ok(written.map_or(Refused(VersionConflict), CanvasSaveOutcome::Ok))
}

fn initialize(c: &Connection) -> Result<(), DbError> {
    sb_sqlite::exec(
        c,
        "
      CREATE TABLE IF NOT EXISTS canvas_states (
        id TEXT PRIMARY KEY,
        session_id TEXT NOT NULL,
        user_id TEXT,
        project_fingerprint TEXT,
        shapes TEXT NOT NULL DEFAULT '[]',
        connections TEXT NOT NULL DEFAULT '[]',
        viewport TEXT,
        version INTEGER NOT NULL DEFAULT 1,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
      )
    ",
    )?;
    // Migrations for databases written before these columns existed.
    for column in [
        "version INTEGER NOT NULL DEFAULT 1",
        "connections TEXT NOT NULL DEFAULT '[]'",
    ] {
        // Already there.
        let _ = sb_sqlite::exec(c, &format!("ALTER TABLE canvas_states ADD COLUMN {column}"));
    }
    sb_sqlite::exec(
        c,
        "CREATE INDEX IF NOT EXISTS idx_canvas_session ON canvas_states(session_id)",
    )?;
    sb_sqlite::exec(
        c,
        "CREATE INDEX IF NOT EXISTS idx_canvas_project ON canvas_states(project_fingerprint)",
    )?;
    // The original prepares every statement here, so a table that cannot take them opens no store.
    for sql in [
        &by_session(),
        VERSION_BY_SESSION,
        INSERT,
        UPSERT,
        UPSERT_VERSIONED,
        DELETE,
        &by_project(),
    ] {
        sb_sqlite::check(c, sql)?;
    }
    Ok(())
}

pub struct CanvasStorage {
    db: Db,
    handle: Handle,
}

impl fmt::Debug for CanvasStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CanvasStorage")
    }
}

impl CanvasStorage {
    /// Over a database the caller opened.
    pub fn new(db: Db, handle: Handle) -> Result<Self, DbError> {
        db.with(&handle, initialize)?;
        Ok(Self { db, handle })
    }

    pub fn get_by_session(&self, session_id: &str) -> Result<Option<CanvasState>, DbError> {
        let params = [Value::from(session_id)];
        let row = self.db.with(&self.handle, move |c| {
            sb_sqlite::get(c, &by_session(), &params)
        })?;
        Ok(row.as_ref().map(CanvasState::from_row))
    }

    /// Save under the precondition `version` states, in one immediate transaction: a refused
    /// precondition is a conflict, not a silent overwrite.
    pub fn save(&self, state: CanvasSave) -> Result<CanvasSaveOutcome, DbError> {
        self.db.with(&self.handle, move |c| {
            sb_sqlite::exec(c, "BEGIN IMMEDIATE")?;
            let outcome = save_in_transaction(c, &state).and_then(|outcome| {
                sb_sqlite::exec(c, "COMMIT")?;
                Ok(outcome)
            });
            if outcome.is_err() && !c.is_autocommit() {
                sb_sqlite::exec(c, "ROLLBACK")?;
            }
            outcome
        })
    }

    pub fn close(&self) -> Result<(), DbError> {
        self.db.close(&self.handle)
    }

    // ── Owner list W10-10: delete and the project listing ──────────────────────────────
    // canvas-storage.ts lines 57-58, 107-113 (their statements) and 239-270.

    pub fn delete(&self, session_id: &str) -> Result<bool, DbError> {
        let params = [Value::from(session_id)];
        let changes = self
            .db
            .with(&self.handle, move |c| sb_sqlite::run(c, DELETE, &params))?;
        Ok(changes > 0)
    }

    pub fn list_by_project(&self, fingerprint: &str) -> Result<Vec<CanvasState>, DbError> {
        let params = [Value::from(fingerprint)];
        let rows = self.db.with(&self.handle, move |c| {
            sb_sqlite::all(c, &by_project(), &params)
        })?;
        Ok(rows.iter().map(CanvasState::from_row).collect())
    }
}
