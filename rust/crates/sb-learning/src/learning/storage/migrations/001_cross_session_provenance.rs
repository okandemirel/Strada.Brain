//! `learning/storage/migrations/001-cross-session-provenance.ts`: the provenance columns, the
//! scope table, and every instinct that exists backfilled as universal.

use sb_js::json::Value;
use sb_sqlite::{Connection, DbError};

use super::Migration;

const NAME: &str = "001-cross-session-provenance";

const SCOPES: &str = "CREATE TABLE IF NOT EXISTS instinct_scopes (
      instinct_id TEXT NOT NULL,
      project_path TEXT NOT NULL,
      created_at INTEGER NOT NULL,
      PRIMARY KEY (instinct_id, project_path),
      FOREIGN KEY (instinct_id) REFERENCES instincts(id) ON DELETE CASCADE
    ) WITHOUT ROWID";

fn up(connection: &Connection, now: f64) -> Result<(), DbError> {
    for column in [
        "origin_session_id TEXT",
        "origin_boot_count INTEGER",
        "cross_session_hit_count INTEGER DEFAULT 0",
        "migrated_at INTEGER",
    ] {
        // A column that is there already is fine.
        let _ = sb_sqlite::run(
            connection,
            &format!("ALTER TABLE instincts ADD COLUMN {column}"),
            &[],
        );
    }
    for statement in [
        SCOPES,
        "CREATE INDEX IF NOT EXISTS idx_instinct_scopes_path ON instinct_scopes(project_path, instinct_id)",
        "INSERT OR IGNORE INTO instinct_scopes (instinct_id, project_path, created_at) SELECT id, '*', created_at FROM instincts",
    ] {
        sb_sqlite::run(connection, statement, &[])?;
    }
    sb_sqlite::run(
        connection,
        "UPDATE instincts SET migrated_at = ? WHERE migrated_at IS NULL",
        &[Value::Number(now)],
    )?;
    Ok(())
}

pub fn migration_001_cross_session_provenance() -> Migration {
    Migration {
        name: NAME.to_owned(),
        up: Box::new(up),
    }
}
