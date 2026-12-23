//! For the crash matrix: a say before and after each call that runs SQL, so that a test build
//! of a program can be stopped at one. It stands where the original's crash run wraps
//! better-sqlite3: one say for the text a caller gave (`exec` of a script is one, and what
//! SQLite runs inside a statement is none), and none after a call that failed.

use std::sync::OnceLock;

use crate::DbError;

static HOOK: OnceLock<fn(&str, &str)> = OnceLock::new();

/// Calls `hook` with `"before"` or `"after"` and the SQL, around every `exec`, `run`, `get`,
/// `all` and `pragma` of this crate, on the thread that makes it. The first hook stays.
pub fn on_statement(hook: fn(&str, &str)) {
    let _ = HOOK.set(hook);
}

pub(crate) fn around<T>(
    sql: &str,
    call: impl FnOnce() -> Result<T, DbError>,
) -> Result<T, DbError> {
    let hook = HOOK.get();
    if let Some(hook) = hook {
        hook("before", sql);
    }
    let out = call()?;
    if let Some(hook) = hook {
        hook("after", sql);
    }
    Ok(out)
}
