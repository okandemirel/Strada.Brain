//! One database copied with SQLite's online backup API, as better-sqlite3's `backup()` drives
//! it, then checkpointed and checked so the copy is one self-contained file.

use std::ffi::c_int;

use rusqlite::backup::{Backup, StepResult};
use sb_js::json::Value;
use sb_sqlite::{Connection, Db, open_backup_destination, open_existing_database, pragma};

use crate::Error;
use crate::fs_safety::{self, exists, stat};

/// Runs `job` on the database thread, where every connection lives.
pub(crate) fn on_db<R: Send + 'static>(
    db: &Db,
    job: impl FnOnce() -> Result<R, Error> + Send + 'static,
) -> Result<R, Error> {
    db.call(move |_| job())
}

/// A failed step carries SQLite's own text for the primary code.
fn step_failure(code: c_int) -> Error {
    Error::from(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(code & 0xff),
        None,
    ))
}

/// An extended "busy" is a busy step too: the original looks at the primary code only.
fn failed_step(code: c_int) -> Result<(), Error> {
    if code & 0xff == rusqlite::ffi::SQLITE_BUSY {
        return Ok(());
    }
    Err(step_failure(code))
}

/// The loop of `lib/methods/backup.js`: a first step of no pages, then a hundred at a time,
/// until nothing remains. A busy step counts as a step. A destination that did not exist is
/// removed again unless SQLite said it was done.
fn transfer(source: &Connection, destination: &str) -> Result<(), Error> {
    let destination = sb_js::trim(destination);
    if !sb_log::node_fs::access(sb_js::path::dirname(destination)) {
        return Err(Error::Type(
            "Cannot save backup because the directory does not exist".to_owned(),
        ));
    }
    // `better-sqlite3` asks with `fs.access`.
    let is_new = !sb_log::node_fs::access(destination);
    let mut target = open_backup_destination(destination)?;
    // The name SQLite has for it, links followed.
    let opened = target.path().unwrap_or_default().to_owned();
    let mut done = false;
    let outcome = Backup::new(source, &mut target)
        .map_err(Error::from)
        .and_then(|backup| {
            let mut pages = 0;
            loop {
                match backup.step(pages) {
                    Ok(StepResult::Done) => done = true,
                    Ok(StepResult::More | StepResult::Busy) => {}
                    Ok(_) => return Err(step_failure(rusqlite::ffi::SQLITE_LOCKED)),
                    Err(rusqlite::Error::SqliteFailure(e, _)) => failed_step(e.extended_code)?,
                    Err(e) => return Err(e.into()),
                }
                if backup.progress().remaining == 0 {
                    return Ok(());
                }
                pages = 100;
            }
        });
    drop(target);
    if is_new && !done {
        let _ = std::fs::remove_file(opened);
    }
    outcome
}

/// `PRAGMA integrity_check`'s first line.
pub(crate) fn integrity_verdict(connection: &Connection) -> Result<String, Error> {
    let rows = pragma(connection, "integrity_check")?;
    let verdict = rows.first().and_then(|row| row.get("integrity_check"));
    Ok(match verdict {
        Some(Value::String(text)) => text.to_string_lossy(),
        _ => "no result".to_owned(),
    })
}

pub(crate) fn remove_sidecars(file: &str) -> Result<(), Error> {
    for suffix in ["-wal", "-shm"] {
        fs_safety::remove(&format!("{file}{suffix}"))?;
    }
    Ok(())
}

/// `backupSqliteDatabase(source, destination)`: the size of the copy.
pub fn backup_sqlite_database(db: &Db, source: &str, destination: &str) -> Result<u64, Error> {
    let (source, destination) = (source.to_owned(), destination.to_owned());
    sb_sqlite::make_dirs(&sb_js::path::dirname(&destination))?;
    on_db(db, move || {
        {
            // Read-only: a backup never writes to the database it copies.
            let connection = open_existing_database(&source, true)?;
            transfer(&connection, &destination)?;
        }
        {
            let check = open_existing_database(&destination, false)?;
            pragma(&check, "wal_checkpoint(TRUNCATE)")?;
            let verdict = integrity_verdict(&check)?;
            if verdict != "ok" {
                return Err(Error::Error(format!(
                    "Backup of {source} failed integrity_check: {verdict}"
                )));
            }
        }
        remove_sidecars(&destination)?;
        Ok(stat(&destination)?.len())
    })
}

#[cfg(test)]
mod tests {
    use rusqlite::ffi::{SQLITE_BUSY_RECOVERY, SQLITE_BUSY_SNAPSHOT, SQLITE_LOCKED_SHAREDCACHE};

    use super::failed_step;

    #[test]
    fn only_the_primary_code_says_whether_a_step_was_busy() {
        assert!(failed_step(SQLITE_BUSY_RECOVERY).is_ok());
        assert!(failed_step(SQLITE_BUSY_SNAPSHOT).is_ok());
        assert!(failed_step(SQLITE_LOCKED_SHAREDCACHE).is_err());
    }
}
