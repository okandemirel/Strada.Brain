//! `database.transaction(f)()` of better-sqlite3, on the database thread.

use sb_sqlite::{Connection, DbError};

/// A savepoint inside a transaction, rolled back when `work` or the commit fails.
pub(crate) fn transaction<T, E: From<DbError>>(
    connection: &Connection,
    work: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let nested = !connection.is_autocommit();
    let (before, after, undo) = if nested {
        (
            "SAVEPOINT `\t_bs3.\t`",
            "RELEASE `\t_bs3.\t`",
            "ROLLBACK TO `\t_bs3.\t`",
        )
    } else {
        ("BEGIN", "COMMIT", "ROLLBACK")
    };
    sb_sqlite::exec(connection, before)?;
    let outcome = work().and_then(|value| {
        sb_sqlite::exec(connection, after)?;
        Ok(value)
    });
    if outcome.is_err() && !connection.is_autocommit() {
        sb_sqlite::exec(connection, undo)?;
        if nested {
            sb_sqlite::exec(connection, after)?;
        }
    }
    outcome
}
