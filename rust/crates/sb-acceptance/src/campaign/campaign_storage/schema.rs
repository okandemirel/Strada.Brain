//! The schema, the columns added since, and opening a database.

use sb_js::json::Value;
use sb_sqlite::{Connection, Db, DbError, Handle, SqliteProfile, configure_sqlite_pragmas};

use super::StorageError;

// The text of the statements is that of the original: the schema of a fresh file is stored as
// written here.
const SCHEMA_SQL: &str = include_str!("schema.sql");

/// A column added after the first schema; `backfill` runs once, in the same transaction as the
/// `ALTER` that adds the column.
struct AddedColumn {
    name: &'static str,
    kind: &'static str,
    backfill: Option<&'static str>,
}

const fn column(name: &'static str, kind: &'static str) -> AddedColumn {
    AddedColumn {
        name,
        kind,
        backfill: None,
    }
}

/// Oldest first.
const ADDED_COLUMNS: [AddedColumn; 22] = [
    column("auto_revive_at", "INTEGER"),
    column("coverage_audit_note", "TEXT"),
    column("gdd_sha256", "TEXT"),
    column("gdd_revision", "INTEGER"),
    column("unmeasurable_revives", "INTEGER"),
    column("implementation_revives", "INTEGER"),
    column("pending_coverage_gaps", "TEXT"),
    column("delivery_revives", "INTEGER"),
    column("stop_requested_at", "INTEGER"),
    column("stop_generation", "INTEGER"),
    column("delivery_rounds_total", "INTEGER"),
    column("delivery_proofs_signature", "TEXT"),
    column("draft_deferred_since", "INTEGER"),
    AddedColumn {
        name: "delivery_reported",
        kind: "INTEGER NOT NULL DEFAULT 0",
        backfill: Some("UPDATE campaigns SET delivery_reported = 1 WHERE state = 'done'"),
    },
    column("plan_coverage", "TEXT"),
    column("independent_review", "TEXT"),
    column("coverage_queue_unreadable", "INTEGER"),
    column("verified_sessions", "TEXT"),
    column("requirements_json", "TEXT"),
    column("scope_gate_since", "INTEGER"),
    column("gdd_to_confirm", "INTEGER"),
    column("started_from", "TEXT"),
];

#[derive(Clone, Copy, Debug, Default)]
pub struct CampaignStorageOptions {
    /// Open an existing database for reading only: no directory, no WAL or pragma writes, no
    /// schema or migrations.
    pub read_only: bool,
}

pub struct CampaignStorage {
    pub(super) db: Db,
    pub(super) handle: Handle,
    pub(super) read_only: bool,
}

impl CampaignStorage {
    pub fn new(
        db: Db,
        db_path: &str,
        options: CampaignStorageOptions,
    ) -> Result<Self, StorageError> {
        if options.read_only {
            let handle = db.open_existing(db_path, true)?;
            db.with(&handle, |c| {
                sb_sqlite::pragma(c, "busy_timeout = 5000").map(|_| ())
            })?;
            return Ok(Self {
                db,
                handle,
                read_only: true,
            });
        }
        sb_sqlite::make_dirs(&sb_js::path::dirname(db_path))?;
        let handle = db.open(db_path)?;
        let (name, home) = (db_path.to_owned(), sb_sqlite::current_strada_home());
        db.with(&handle, move |c| {
            configure_sqlite_pragmas(c, &name, SqliteProfile::Tasks, &home)
        })?;
        let ready = db.with(&handle, |c| {
            sb_sqlite::exec(c, SCHEMA_SQL)?;
            add_missing_columns(c)
        });
        if let Err(error) = ready {
            db.close(&handle)?;
            return Err(error.into());
        }
        Ok(Self {
            db,
            handle,
            read_only: false,
        })
    }

    /// For tests: the file the store is open on.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn database_file(&self) -> Result<String, StorageError> {
        Ok(self.db.with(&self.handle, |c| {
            let rows = sb_sqlite::all(c, "PRAGMA database_list", &[])?;
            Ok(rows
                .first()
                .and_then(|row| row.get("file"))
                .and_then(sb_js::json::Value::as_str)
                .map(sb_js::JsString::to_string_lossy)
                .unwrap_or_default())
        })?)
    }

    /// Runs `job` with the connection, on the database thread.
    pub(super) fn with<R: Send + 'static>(
        &self,
        job: impl FnOnce(&Connection) -> Result<R, DbError> + Send + 'static,
    ) -> Result<R, StorageError> {
        Ok(self.db.with(&self.handle, job)?)
    }

    /// A read-only open never migrates, so a database an older daemon wrote has none of the
    /// later tables. A read-write open created them.
    pub(super) fn table_missing(&self, table: &str) -> Result<bool, StorageError> {
        if !self.read_only {
            return Ok(false);
        }
        let name = Value::from(table);
        self.with(move |c| {
            Ok(sb_sqlite::get(
                c,
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
                &[name],
            )?
            .is_none())
        })
    }

    /// Whether the database is still usable.
    pub fn is_open(&self) -> bool {
        self.db.with(&self.handle, |_| Ok(())).is_ok()
    }

    pub fn close(&self) -> Result<(), StorageError> {
        Ok(self.db.close(&self.handle)?)
    }
}

fn present(c: &Connection) -> Result<Vec<String>, DbError> {
    Ok(sb_sqlite::all(c, "PRAGMA table_info(campaigns)", &[])?
        .iter()
        .filter_map(|row| row.get("name").and_then(Value::as_str))
        .map(|name| name.to_string_lossy())
        .collect())
}

/// Brings an older database up to `ADDED_COLUMNS`. Only the missing columns are added, and a
/// failure that did not leave the column behind is thrown.
fn add_missing_columns(c: &Connection) -> Result<(), DbError> {
    let have = present(c)?;
    for column in &ADDED_COLUMNS {
        if have.iter().any(|name| name == column.name) {
            continue;
        }
        let added = transaction(c, || {
            sb_sqlite::exec(
                c,
                &format!(
                    "ALTER TABLE campaigns ADD COLUMN {} {}",
                    column.name, column.kind
                ),
            )?;
            match column.backfill {
                Some(sql) => sb_sqlite::exec(c, sql),
                None => Ok(()),
            }
        });
        if let Err(error) = added {
            // Another process sharing the database added it first: that is done.
            if present(c)?.iter().any(|name| name == column.name) {
                continue;
            }
            return Err(error);
        }
    }
    Ok(())
}

/// `database.transaction(work)()` of better-sqlite3, outside any other transaction.
fn transaction(c: &Connection, work: impl FnOnce() -> Result<(), DbError>) -> Result<(), DbError> {
    sb_sqlite::exec(c, "BEGIN")?;
    let outcome = work().and_then(|()| sb_sqlite::exec(c, "COMMIT"));
    if outcome.is_err() && !c.is_autocommit() {
        sb_sqlite::exec(c, "ROLLBACK")?;
    }
    outcome
}
