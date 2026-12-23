//! For the crash matrix: a say before and after each statement, so that a test build of a
//! program can be stopped at one.

use std::sync::OnceLock;

use rusqlite::Connection;
use rusqlite::trace::{TraceEvent, TraceEventCodes};

static HOOK: OnceLock<fn(&str, &str)> = OnceLock::new();

/// Calls `hook` with `"before"` or `"after"` and the statement's text, around every statement
/// of every connection opened from now on, on the thread that runs it. The first hook stays.
pub fn on_statement(hook: fn(&str, &str)) {
    let _ = HOOK.set(hook);
}

pub(crate) fn watch(connection: &Connection) {
    if HOOK.get().is_some() {
        connection.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_PROFILE,
            Some(trace),
        );
    }
}

fn trace(event: TraceEvent<'_>) {
    let Some(hook) = HOOK.get() else { return };
    match event {
        // `-- ...` is a trigger or a statement SQLite runs inside another.
        TraceEvent::Stmt(_, sql) if !sql.starts_with("--") => hook("before", sql),
        TraceEvent::Profile(statement, _) => hook("after", &statement.sql()),
        _ => {}
    }
}
