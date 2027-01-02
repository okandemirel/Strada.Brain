//! `memory/unified/sqlite-pragmas.ts`.

use rusqlite::Connection;
use sb_js::json::{Object, Value};

use crate::{DbError, assert_no_maintenance_exclusion, exec, pragma};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqliteProfile {
    Memory,
    Learning,
    Tasks,
    Preferences,
    Identity,
    Daemon,
    Balanced,
}

impl SqliteProfile {
    pub const ALL: [SqliteProfile; 7] = [
        Self::Memory,
        Self::Learning,
        Self::Tasks,
        Self::Preferences,
        Self::Identity,
        Self::Daemon,
        Self::Balanced,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Learning => "learning",
            Self::Tasks => "tasks",
            Self::Preferences => "preferences",
            Self::Identity => "identity",
            Self::Daemon => "daemon",
            Self::Balanced => "balanced",
        }
    }

    /// The `cache_size` pragma: negative is KiB.
    fn cache_size(self) -> i32 {
        match self {
            Self::Memory | Self::Learning => -16000,
            Self::Tasks | Self::Balanced => -8000,
            Self::Preferences | Self::Identity => -2000,
            Self::Daemon => -4000,
        }
    }
}

/// `configureSqlitePragmas(db, profile)`; `name` is `db.name`, and `strada_home` is where the
/// maintenance lock is looked for.
pub fn configure_sqlite_pragmas(
    connection: &Connection,
    name: &str,
    profile: SqliteProfile,
    strada_home: &str,
) -> Result<(), DbError> {
    assert_no_maintenance_exclusion(strada_home, &format!("open {name}"))?;
    let cache_size = format!("cache_size = {}", profile.cache_size());
    for source in [
        "journal_mode = WAL",
        "synchronous = NORMAL",
        &cache_size,
        "temp_store = memory",
        "busy_timeout = 5000",
        "foreign_keys = ON",
    ] {
        pragma(connection, source)?;
    }
    Ok(())
}

/// The `integrity_check` column of each row.
fn integrity_check(connection: &Connection) -> Result<Vec<String>, DbError> {
    Ok(pragma(connection, "integrity_check")?
        .iter()
        .map(|row: &Object| {
            row.get("integrity_check")
                .and_then(Value::as_str)
                .map(|s| s.to_string_lossy())
                .unwrap_or_default()
        })
        .collect())
}

fn is_ok(rows: &[String]) -> bool {
    matches!(rows, [only] if only == "ok")
}

fn first_three(rows: &[String]) -> String {
    rows.iter().take(3).cloned().collect::<Vec<_>>().join(" | ")
}

/// `String(error)`.
fn thrown(error: &DbError) -> String {
    format!("{}: {}", error.name(), error.message())
}

/// The module's own safe logger: the console when no logger was created.
fn warn(message: String) {
    match sb_log::get_logger_safe().get() {
        // A log call never fails the caller.
        Some(logger) => {
            let _ = logger.warn(message, None);
        }
        None => sb_log::patient::console_error(&message),
    }
}

/// `validateAndRepairSqlite(db, profile)`: true when the file is sound, or was made so by a
/// `REINDEX`.
pub fn validate_and_repair_sqlite(connection: &Connection, profile: SqliteProfile) -> bool {
    // Not fatal: there may be no WAL yet.
    let _ = pragma(connection, "wal_checkpoint(RESTART)");
    let name = profile.name();
    let result = match integrity_check(connection) {
        Ok(result) => result,
        Err(e) => {
            warn(format!(
                "[sqlite:{name}] integrity_check could not run: {}",
                thrown(&e)
            ));
            return false;
        }
    };
    if is_ok(&result) {
        return true;
    }
    match exec(connection, "REINDEX").and_then(|()| integrity_check(connection)) {
        Ok(again) => {
            let repaired = is_ok(&again);
            if !repaired {
                warn(format!(
                    "[sqlite:{name}] integrity_check still failing after REINDEX: {}",
                    first_three(&again)
                ));
            }
            repaired
        }
        Err(e) => {
            warn(format!(
                "[sqlite:{name}] integrity_check failed ({}) and REINDEX threw: {}",
                first_three(&result),
                thrown(&e)
            ));
            false
        }
    }
}
