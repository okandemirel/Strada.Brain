//! The schema, the columns added since a store was first written, and the statements.

use sb_js::json::{Object, Value};
use sb_log::{Meta, get_logger_safe};
use sb_sqlite::{Connection, DbError};

// The text is that of the original: the schema of a fresh file is stored as written here.
pub(super) const METRICS_SCHEMA_SQL: &str = include_str!("schema.sql");

pub(super) const INSERT: &str = r#"
      INSERT OR REPLACE INTO task_metrics
      (id, session_id, parent_task_id, task_type, task_description, completion_status,
       paor_iterations, tool_call_count, instinct_ids, instinct_count,
       started_at, completed_at, duration_ms)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
    "#;
pub(super) const INSERT_RETRIEVAL: &str = r#"
      INSERT OR REPLACE INTO retrieval_metrics
      (id, retrieval_time_ms, candidates_loaded, instincts_scanned, scope_filtered, insights_returned, recorded_at)
      VALUES (?, ?, ?, ?, ?, ?, ?)
    "#;
pub(super) const INSTINCT_LEADERBOARD: &str = r#"
      SELECT
        instinct_id,
        SUM(usage_count) as usage_count,
        SUM(success_count) * 1.0 / SUM(usage_count) as task_success_rate
      FROM (
        SELECT j.value as instinct_id, COUNT(*) as usage_count,
          SUM(CASE WHEN tm.completion_status = 'success' THEN 1 ELSE 0 END) as success_count
        FROM task_metrics tm, json_each(tm.instinct_ids) j
        GROUP BY j.value
        UNION ALL
        SELECT instinct_id, usage_count, success_count FROM instinct_usage_rollup
      )
      GROUP BY instinct_id
      ORDER BY usage_count DESC
      LIMIT ?
    "#;

fn has_column(c: &Connection, table: &str, column: &str) -> Result<bool, DbError> {
    Ok(sb_sqlite::pragma(c, &format!("table_info({table})"))?
        .iter()
        .any(|row: &Object| {
            row.get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| *name == column)
        }))
}

/// Each column added after a store was first written; one that cannot be added is logged.
pub(super) fn add_missing_columns(c: &Connection) -> Result<(), DbError> {
    for (table, column, kind) in [
        (
            "retrieval_metrics",
            "candidates_loaded",
            "INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "retrieval_metrics_rollup",
            "candidates_loaded_sum",
            "INTEGER NOT NULL DEFAULT 0",
        ),
    ] {
        if has_column(c, table, column)? {
            continue;
        }
        if let Err(error) = sb_sqlite::exec(
            c,
            &format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"),
        ) {
            let mut meta = Meta::new();
            meta.insert("table", table);
            meta.insert("column", column);
            meta.insert("error", error.message());
            // A warning that cannot be written fails nothing here: its text is short.
            let _ = get_logger_safe().warn("Metrics column could not be added", Some(meta));
        }
    }
    Ok(())
}
