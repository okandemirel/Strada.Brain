//! The tables, their migrations and the backfills of an older database.

use sb_js::json::{Object, Value};
use sb_rt::date_now;
use sb_sqlite::{Connection, DbError, all, exec, get};

use super::super::framework_types::UNATTRIBUTED_PROJECT_ID;
use super::{FrameworkKnowledgeStore, StoreError, column, execute, text_of, transaction};

/// The text of the original: it is stored in `sqlite_master`.
const SCHEMA_SQL: &str = include_str!("schema.sql");
const MIGRATE_SNAPSHOT_KEY_SQL: &str = include_str!("migrate_snapshot_key.sql");

fn migrate_columns(c: &Connection) -> Result<(), DbError> {
    let columns = all(c, "PRAGMA table_info(framework_metadata)", &[])?;
    if !columns
        .iter()
        .any(|row| text_of(row, "name") == "last_content_hash")
    {
        exec(
            c,
            "ALTER TABLE framework_metadata ADD COLUMN last_content_hash TEXT",
        )?;
    }
    Ok(())
}

/// A database keyed by `(package_id, extracted_at)` is rebuilt with the source in the key.
fn migrate_snapshot_primary_key(c: &Connection) -> Result<(), DbError> {
    let columns = all(c, "PRAGMA table_info(framework_snapshots)", &[])?;
    if columns.is_empty()
        || columns.iter().any(|row| {
            matches!(row.get("pk"), Some(Value::Number(pk)) if *pk > 0.0)
                && text_of(row, "name") == "source_path"
        })
    {
        return Ok(());
    }
    transaction(c, || {
        exec(c, MIGRATE_SNAPSHOT_KEY_SQL)?;
        // The old table's indexes went with it.
        exec(c, SCHEMA_SQL)
    })
}

fn count(c: &Connection, sql: &str) -> Result<f64, DbError> {
    Ok(
        match get(c, sql, &[])?.as_ref().and_then(|row| row.get("n")) {
            Some(Value::Number(n)) => *n,
            _ => 0.0,
        },
    )
}

/// Attributes what is known per package to the source the latest snapshot names.
fn backfill_source_keying(c: &Connection, now: f64) -> Result<(), DbError> {
    if count(c, "SELECT COUNT(*) AS n FROM framework_source_metadata")? > 0.0 {
        return Ok(());
    }
    let rows = all(
        c,
        "
      SELECT m.package_id AS package_id, m.last_sync_at, m.last_version, m.last_git_hash, m.last_content_hash, m.sync_count,
             s.source_path AS source_path, s.source_origin AS source_origin
      FROM framework_metadata m
      JOIN framework_snapshots s ON s.package_id = m.package_id
      WHERE s.extracted_at = (SELECT MAX(extracted_at) FROM framework_snapshots WHERE package_id = m.package_id)
    ",
        &[],
    )?;
    if rows.is_empty() {
        return Ok(());
    }
    let insert_meta = "
      INSERT OR IGNORE INTO framework_source_metadata
        (package_id, source_path, source_origin, last_sync_at, last_version, last_git_hash, last_content_hash, sync_count)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?)
    ";
    let insert_live = "
      INSERT OR IGNORE INTO framework_live_source (package_id, source_path, updated_at) VALUES (?, ?, ?)
    ";
    sb_sqlite::check(c, insert_meta)?;
    sb_sqlite::check(c, insert_live)?;
    transaction(c, || {
        for row in &rows {
            let or = |name: &str, fallback: f64| match column(row, name) {
                Value::Null | Value::Undefined => Value::from(fallback),
                value => value,
            };
            execute(
                c,
                insert_meta,
                &[
                    column(row, "package_id"),
                    column(row, "source_path"),
                    column(row, "source_origin"),
                    column(row, "last_sync_at"),
                    column(row, "last_version"),
                    column(row, "last_git_hash"),
                    column(row, "last_content_hash"),
                    or("sync_count", 0.0),
                ],
            )?;
            if text_of(row, "source_origin") == "local" {
                execute(
                    c,
                    insert_live,
                    &[
                        column(row, "package_id"),
                        column(row, "source_path"),
                        or("last_sync_at", now),
                    ],
                )?;
            }
        }
        Ok(())
    })
}

/// Rows written before origin was a fact about a project belong to no project.
fn backfill_project_sources(c: &Connection, now: f64) -> Result<(), DbError> {
    if count(c, "SELECT COUNT(*) AS n FROM framework_project_source")? > 0.0 {
        return Ok(());
    }
    let rows: Vec<Object> = all(
        c,
        "SELECT package_id, source_path, source_origin FROM framework_source_metadata",
        &[],
    )?;
    if rows.is_empty() {
        return Ok(());
    }
    let insert = "
      INSERT OR IGNORE INTO framework_project_source
        (project_id, package_id, source_path, source_origin, updated_at)
      VALUES (?, ?, ?, ?, ?)
    ";
    sb_sqlite::check(c, insert)?;
    transaction(c, || {
        for row in &rows {
            execute(
                c,
                insert,
                &[
                    Value::from(UNATTRIBUTED_PROJECT_ID),
                    column(row, "package_id"),
                    column(row, "source_path"),
                    column(row, "source_origin"),
                    Value::from(now),
                ],
            )?;
        }
        Ok(())
    })
}

impl FrameworkKnowledgeStore {
    /// Creates the tables and indexes, and brings an older database up to them.
    ///
    /// # Errors
    ///
    /// What SQLite refuses.
    pub fn initialize(&self) -> Result<(), StoreError> {
        let now = date_now();
        self.with(move |c| {
            exec(c, SCHEMA_SQL)?;
            migrate_columns(c)?;
            migrate_snapshot_primary_key(c)?;
            backfill_source_keying(c, now)?;
            backfill_project_sources(c, now)
        })
    }
}
