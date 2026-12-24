//! `new Database(filename)` of better-sqlite3: the trimmed name, the directory that has to be
//! there, no URI names, defensive mode, a 5 s busy timeout and extended result codes.

use std::path::Path;

use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags};

use crate::DbError;

/// Room for every statement a store keeps as a field.
const STATEMENT_CACHE: usize = 128;

pub fn open_database(filename_given: &str) -> Result<Connection, DbError> {
    open_with(
        filename_given,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    )
}

/// `new Database(filename, { fileMustExist: true })`, and with `readonly` beside it.
pub fn open_existing_database(filename: &str, readonly: bool) -> Result<Connection, DbError> {
    let access = if readonly {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    open_with(filename, access)
}

/// The destination of better-sqlite3's `backup()`: opened as the C API opens it, with no busy
/// timeout and no defensive mode. The name is the one `backup()` was given, already trimmed.
pub fn open_backup_destination(filename: &str) -> Result<Connection, DbError> {
    let filename = filename.split('\0').next().unwrap_or_default();
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = open_plain(filename, flags)?;
    connection.busy_timeout(std::time::Duration::ZERO)?;
    Ok(connection)
}

/// rusqlite adds the path to the message of a failed open; better-sqlite3 does not.
fn open_plain(filename: &str, flags: OpenFlags) -> Result<Connection, DbError> {
    Connection::open_with_flags(filename, flags).map_err(|e| match DbError::from(e) {
        DbError::Sqlite { code, message } => DbError::Sqlite {
            code,
            message: match message.strip_suffix(&format!(": {filename}")) {
                Some(plain) => plain.to_owned(),
                None => message,
            },
        },
        other => other,
    })
}

fn open_with(filename_given: &str, access: OpenFlags) -> Result<Connection, DbError> {
    let filename = sb_js::trim(filename_given);
    let anonymous = filename.is_empty() || filename == ":memory:";
    if !anonymous
        && !filename.starts_with("file:")
        && !Path::new(&sb_js::path::dirname(filename)).exists()
    {
        return Err(DbError::Type(
            "Cannot open database because the directory does not exist".to_owned(),
        ));
    }
    // SQLite is handed a C string: a name with a NUL in it opens the file named before the NUL.
    let filename = filename.split('\0').next().unwrap_or_default();
    // rusqlite adds EXRESCODE, and its own busy timeout is the 5 s of better-sqlite3.
    let flags = access | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = open_plain(filename, flags)?;
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    connection.set_prepared_statement_cache_capacity(STATEMENT_CACHE);
    Ok(connection)
}
