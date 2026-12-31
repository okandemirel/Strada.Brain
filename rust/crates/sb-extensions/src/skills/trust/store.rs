//! The trust database: one row per (project, skill), written in immediate transactions.

use sb_js::JsString;
use sb_js::json::{Object, Value, parse};
use sb_js::path;
use sb_sqlite::{Db, Handle, all, check, exec, get, pragma, run};

use crate::error::SkillError;
use crate::skills::{World, make_dirs, read_text};

#[derive(Clone, Debug, PartialEq)]
pub struct TrustedSkillRecord {
    /// sha256 over the skill's content at approval time.
    pub sha256: String,
    /// Number of files the hash covered; absent on the oldest records.
    pub file_count: Option<f64>,
    pub approved_at_iso: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkillTrustEntry {
    pub skill_key: String,
    pub record: TrustedSkillRecord,
}

/// `<app home>/trusted-skills.db`, one left at `~/.strada` staying in use.
pub fn trusted_skills_db_path(world: &World) -> String {
    world.strada_home_entry("trusted-skills.db")
}

/// `<app home>/trusted-skills.json`, the record of earlier versions.
pub fn legacy_trusted_skills_json_path(world: &World) -> String {
    world.strada_home_entry("trusted-skills.json")
}

#[derive(Clone, Debug, Default)]
pub struct SkillTrustStoreOptions {
    /// Defaults to [`trusted_skills_db_path`].
    pub path: Option<String>,
    /// How long a competing writer waits.
    pub busy_timeout_ms: Option<f64>,
    /// `Some(false)` opens without importing a legacy JSON record.
    pub import_legacy_json: Option<bool>,
}

/// Marker row that makes the legacy import happen exactly once.
pub const LEGACY_JSON_IMPORT_MARKER: &str = "import-trusted-skills-json-v1";

const TRUST_BUSY_TIMEOUT_MS: f64 = 5_000.0;

const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS trusted_skills (
  project_id      TEXT NOT NULL,
  skill_key       TEXT NOT NULL,
  sha256          TEXT NOT NULL,
  file_count      INTEGER CHECK (file_count IS NULL OR file_count >= 0),
  approved_at_iso TEXT NOT NULL,
  PRIMARY KEY (project_id, skill_key)
);
CREATE TABLE IF NOT EXISTS trust_migrations (
  name       TEXT PRIMARY KEY NOT NULL,
  applied_at INTEGER NOT NULL
);
";

const SELECT_ONE: &str = "SELECT skill_key, sha256, file_count, approved_at_iso FROM trusted_skills WHERE project_id = ? AND skill_key = ?";
const SELECT_PROJECT: &str = "SELECT skill_key, sha256, file_count, approved_at_iso FROM trusted_skills WHERE project_id = ? ORDER BY skill_key";
const UPSERT: &str =
    "INSERT INTO trusted_skills (project_id, skill_key, sha256, file_count, approved_at_iso)
     VALUES (?, ?, ?, ?, ?)
     ON CONFLICT(project_id, skill_key) DO UPDATE SET
       sha256 = excluded.sha256,
       file_count = excluded.file_count,
       approved_at_iso = excluded.approved_at_iso";
const DELETE_ONE: &str = "DELETE FROM trusted_skills WHERE project_id = ? AND skill_key = ?";
const LEGACY_INSERT: &str =
    "INSERT INTO trusted_skills (project_id, skill_key, sha256, file_count, approved_at_iso)
     VALUES (?, ?, ?, ?, ?)
     ON CONFLICT(project_id, skill_key) DO NOTHING";
const MARK: &str = "INSERT OR IGNORE INTO trust_migrations (name, applied_at) VALUES (?, ?)";
const MARKER: &str = "SELECT 1 FROM trust_migrations WHERE name = ?";

fn text(row: &Object, column: &str) -> String {
    row.get(column)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

fn row_to_record(row: &Object) -> TrustedSkillRecord {
    TrustedSkillRecord {
        sha256: text(row, "sha256"),
        file_count: row.get("file_count").and_then(Value::as_number),
        approved_at_iso: text(row, "approved_at_iso"),
    }
}

/// `db.transaction(body).immediate()`.
fn immediate<T>(
    connection: &sb_sqlite::Connection,
    body: impl FnOnce() -> Result<T, sb_sqlite::DbError>,
) -> Result<T, sb_sqlite::DbError> {
    exec(connection, "BEGIN IMMEDIATE")?;
    let done = body().and_then(|value| exec(connection, "COMMIT").map(|()| value));
    if done.is_err() && !connection.is_autocommit() {
        exec(connection, "ROLLBACK")?;
    }
    done
}

pub struct SkillTrustStore {
    /// The database backing this store.
    pub path: String,
    db: Db,
    handle: Handle,
}

impl SkillTrustStore {
    pub fn get(
        &self,
        project_id: &str,
        skill_key: &str,
    ) -> Result<Option<TrustedSkillRecord>, SkillError> {
        let params = [Value::from(project_id), Value::from(skill_key)];
        let row = self
            .db
            .with(&self.handle, move |c| get(c, SELECT_ONE, &params))?;
        Ok(row.as_ref().map(row_to_record))
    }

    /// Every approval recorded for one project.
    pub fn list(&self, project_id: &str) -> Result<Vec<SkillTrustEntry>, SkillError> {
        let params = [Value::from(project_id)];
        let rows = self
            .db
            .with(&self.handle, move |c| all(c, SELECT_PROJECT, &params))?;
        Ok(rows
            .iter()
            .map(|row| SkillTrustEntry {
                skill_key: text(row, "skill_key"),
                record: row_to_record(row),
            })
            .collect())
    }

    /// Upserts exactly (project, skill) inside one immediate transaction.
    pub fn approve(
        &self,
        project_id: &str,
        skill_key: &str,
        record: &TrustedSkillRecord,
    ) -> Result<(), SkillError> {
        let params = [
            Value::from(project_id),
            Value::from(skill_key),
            Value::from(record.sha256.as_str()),
            record.file_count.map_or(Value::Null, Value::Number),
            Value::from(record.approved_at_iso.as_str()),
        ];
        self.db.with(&self.handle, move |c| {
            immediate(c, || run(c, UPSERT, &params).map(|_| ()))
        })?;
        Ok(())
    }

    /// Deletes exactly (project, skill); whether a row existed.
    pub fn revoke(&self, project_id: &str, skill_key: &str) -> Result<bool, SkillError> {
        let params = [Value::from(project_id), Value::from(skill_key)];
        Ok(self.db.with(&self.handle, move |c| {
            immediate(c, || run(c, DELETE_ONE, &params).map(|changes| changes > 0))
        })?)
    }

    pub fn close(&self) -> Result<(), SkillError> {
        self.db.close(&self.handle)?;
        Ok(())
    }
}

/// Opens (creating if needed) the trust database.
pub fn open_skill_trust_store(
    world: &World,
    options: SkillTrustStoreOptions,
) -> Result<SkillTrustStore, SkillError> {
    let path = options
        .path
        .unwrap_or_else(|| trusted_skills_db_path(world));
    make_dirs(&path::dirname(&path))?;
    let db = world.db.clone();
    let handle = db.open(&path)?;
    let store = SkillTrustStore { path, db, handle };
    let timeout = options
        .busy_timeout_ms
        .unwrap_or(TRUST_BUSY_TIMEOUT_MS)
        .max(0.0);
    let busy = format!(
        "busy_timeout = {}",
        sb_js::number::number_to_string(timeout)
    );
    store.db.with(&store.handle, move |c| {
        pragma(c, "journal_mode = WAL")?;
        // Trust records are a security boundary: durability over speed.
        pragma(c, "synchronous = FULL")?;
        pragma(c, &busy)?;
        pragma(c, "temp_store = memory")?;
        // The schema only when it is missing: creating takes the write lock, which would make
        // opening fail while another process commits.
        let tables = all(
            c,
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name IN ('trusted_skills', 'trust_migrations')",
            &[],
        )?;
        if tables.len() < 2 {
            exec(c, SCHEMA_SQL)?;
        }
        Ok(())
    })?;
    if options.import_legacy_json != Some(false) {
        import_legacy_json_once(&store, &legacy_trusted_skills_json_path(world))?;
    }
    store.db.with(&store.handle, |c| {
        for sql in [SELECT_ONE, SELECT_PROJECT, UPSERT, DELETE_ONE] {
            check(c, sql)?;
        }
        Ok(())
    })?;
    Ok(store)
}

/// The members of a JavaScript object (an array's are its indices).
fn members(value: &Value) -> Option<Vec<(JsString, Value)>> {
    match value {
        Value::Object(o) => Some(o.iter().map(|(k, v)| (k.clone(), v.clone())).collect()),
        Value::Array(items) => Some(
            items
                .iter()
                .enumerate()
                .map(|(i, v)| (JsString::from(i.to_string().as_str()), v.clone()))
                .collect(),
        ),
        _ => None,
    }
}

/// The rows of the legacy file, each as the four leading parameters of the insert.
fn legacy_rows(projects: &[(JsString, Value)]) -> Vec<[Value; 5]> {
    let mut rows = Vec::new();
    for (project_id, skills) in projects {
        for (skill_key, record) in members(skills).unwrap_or_default() {
            let Some(sha256) = record
                .get("sha256")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let file_count = record
                .get("fileCount")
                .and_then(Value::as_number)
                .filter(|n| n.fract() == 0.0 && *n >= 0.0);
            let approved_at = record
                .get("approvedAtIso")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .cloned()
                .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".into());
            rows.push([
                Value::String(project_id.clone()),
                Value::String(skill_key),
                Value::String(sha256.clone()),
                file_count.map_or(Value::Null, Value::Number),
                Value::String(approved_at),
            ]);
        }
    }
    rows
}

/// Imports `trusted-skills.json` once: records and marker commit together, a database row wins,
/// and the file is renamed away afterwards. One that cannot be parsed is left in place.
fn import_legacy_json_once(store: &SkillTrustStore, json_path: &str) -> Result<(), SkillError> {
    if std::fs::metadata(json_path).is_err() {
        return Ok(());
    }
    let marked = |c: &sb_sqlite::Connection| {
        get(c, MARKER, &[Value::from(LEGACY_JSON_IMPORT_MARKER)]).map(|row| row.is_some())
    };
    if store.db.with(&store.handle, marked)? {
        return Ok(());
    }
    let Ok(raw) = read_text(json_path) else {
        return Ok(());
    };
    let Some(projects) = parse(&raw)
        .ok()
        .and_then(|parsed| parsed.get("projects").and_then(members))
    else {
        return Ok(());
    };
    let rows = legacy_rows(&projects);
    let now = sb_rt::date_now();
    store.db.with(&store.handle, move |c| {
        // Prepared before the transaction begins: a table they do not fit is named by them.
        check(c, LEGACY_INSERT)?;
        check(c, MARK)?;
        immediate(c, || {
            // Another process may have imported while this one waited for the lock.
            if marked(c)? {
                return Ok(());
            }
            for row in &rows {
                run(c, LEGACY_INSERT, row)?;
            }
            run(
                c,
                MARK,
                &[Value::from(LEGACY_JSON_IMPORT_MARKER), Value::Number(now)],
            )?;
            Ok(())
        })
    })?;
    // The marker already prevents a reimport; these stop a stale file looking meaningful.
    let _ = sb_log::node_fs::rename(json_path, format!("{json_path}.imported"));
    let _ = std::fs::remove_file(format!("{json_path}.lock"));
    Ok(())
}

pub(crate) fn with_trust_store<T>(
    world: &World,
    body: impl FnOnce(&SkillTrustStore) -> Result<T, SkillError>,
) -> Result<T, SkillError> {
    let store = open_skill_trust_store(world, SkillTrustStoreOptions::default())?;
    let result = body(&store);
    store.close()?;
    result
}

/// The record for (project, skill). Asking never brings the database into being.
pub(crate) fn read_trusted_record(
    world: &World,
    project_id: &str,
    skill_key: &str,
) -> Result<Option<TrustedSkillRecord>, SkillError> {
    let absent = |p: String| std::fs::metadata(p).is_err();
    if absent(trusted_skills_db_path(world)) && absent(legacy_trusted_skills_json_path(world)) {
        return Ok(None);
    }
    with_trust_store(world, |store| store.get(project_id, skill_key))
}
