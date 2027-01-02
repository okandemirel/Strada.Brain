//! Every database is opened read-only, with `query_only`. A WAL database with no `-wal`/`-shm`
//! beside it is read from a copy in memory, so not even those appear.

use std::fs::File;
use std::io::{self, Read};

use rusqlite::MAIN_DB;
use sb_js::json::{Object, Value};
use sb_sqlite::{Connection, DbError};

use super::js::{ScoreError, blob_bytes, column_number, template};

/// A database the card was told of: open, or the cause it is not.
pub struct Source {
    pub label: &'static str,
    pub path: Option<String>,
    pub db: Option<Connection>,
    pub cause: Option<String>,
}

impl Source {
    /// `src.path`, as a template literal would print it.
    #[must_use]
    pub fn shown_path(&self) -> &str {
        self.path.as_deref().unwrap_or("null")
    }

    #[must_use]
    pub fn cause_text(&self) -> &str {
        self.cause.as_deref().unwrap_or("null")
    }
}

/// `existsSync`.
#[must_use]
pub fn exists(path: &str) -> bool {
    std::fs::metadata(sb_js::path::named(path)).is_ok()
}

/// `process.cwd()`.
#[must_use]
pub fn cwd() -> String {
    std::env::current_dir().map_or_else(|_| ".".to_owned(), |p| p.to_string_lossy().into_owned())
}

/// `path.resolve(p)`.
#[must_use]
pub fn resolve(path: &str) -> String {
    sb_js::path::resolve(&[path], cwd)
}

/// What Node throws when the file system refuses.
#[must_use]
pub fn node_message(error: &io::Error, call: &str) -> String {
    format!(
        "{}, {}",
        sb_log::node_fs::reason(error),
        sb_log::node_fs::call(call)
    )
}

/// The 100 bytes of `readHeader`, as far as the file has them.
fn header(path: &str) -> Result<Vec<u8>, String> {
    let file = File::open(sb_js::path::named(path))
        .map_err(|e| node_message(&e, &format!("open '{path}'")))?;
    let mut out = Vec::new();
    file.take(100)
        .read_to_end(&mut out)
        .map_err(|e| node_message(&e, "read"))?;
    Ok(out)
}

/// `new Database(bytes, { readonly: true })`.
fn from_bytes(bytes: &[u8]) -> Result<Connection, DbError> {
    let mut db = Connection::open_in_memory()?;
    db.deserialize_read_exact(MAIN_DB, bytes, bytes.len(), true)?;
    db.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    Ok(db)
}

fn open(abs: &str) -> Result<Connection, String> {
    let wal_mode = header(abs)?.get(18) == Some(&2);
    let sidecars = exists(&format!("{abs}-wal")) || exists(&format!("{abs}-shm"));
    let sqlite = |e: DbError| e.message().to_owned();
    let db = if wal_mode && !sidecars {
        let mut bytes = std::fs::read(sb_js::path::named(abs))
            .map_err(|e| node_message(&e, &format!("open '{abs}'")))?;
        if let Some(versions) = bytes.get_mut(18..20) {
            versions.fill(1);
        }
        from_bytes(&bytes).map_err(sqlite)?
    } else {
        sb_sqlite::open_existing_database(abs, true).map_err(sqlite)?
    };
    sb_sqlite::pragma(&db, "query_only = ON").map_err(sqlite)?;
    sb_sqlite::pragma(&db, "busy_timeout = 5000").map_err(sqlite)?;
    // A file that is not a database fails here, not halfway through a rung.
    sb_sqlite::get(&db, "SELECT count(*) FROM sqlite_master", &[]).map_err(sqlite)?;
    Ok(db)
}

#[must_use]
pub fn open_read_only(label: &'static str, path: &str) -> Source {
    if path.is_empty() {
        return Source {
            label,
            path: None,
            db: None,
            cause: Some(format!("no {label} path was given")),
        };
    }
    let abs = resolve(path);
    let (db, cause) = if !exists(&abs) {
        (None, Some(format!("{label} not found at {abs}")))
    } else {
        match open(&abs) {
            Ok(db) => (Some(db), None),
            Err(message) => (
                None,
                Some(format!(
                    "{label} at {abs} could not be opened read-only: {message}"
                )),
            ),
        }
    };
    Source {
        label,
        path: Some(abs),
        db,
        cause,
    }
}

pub fn has_table(db: &Connection, name: &str) -> Result<bool, ScoreError> {
    let sql = "SELECT 1 FROM sqlite_master WHERE type IN ('table', 'view') AND name = ?";
    Ok(sb_sqlite::get(db, sql, &[Value::from(name)])?.is_some())
}

/// The names `PRAGMA table_info` gives.
pub fn columns_of(db: &Connection, table: &str) -> Result<Vec<String>, ScoreError> {
    let rows = sb_sqlite::all(db, &format!("PRAGMA table_info({table})"), &[])?;
    rows.iter()
        .map(|c| match c.get("name") {
            Some(name) => Ok(template(name)?.to_string_lossy()),
            None => Ok(String::new()),
        })
        .collect()
}

/// `db.prepare(sql).get(...params)` of parameters read from columns: a blob goes into the text as a
/// literal, in the place of its `?`.
pub fn get_bound(
    db: &Connection,
    sql: &str,
    params: &[Value],
) -> Result<Option<Object>, ScoreError> {
    let mut pieces = sql.split('?');
    let mut text = pieces.next().unwrap_or_default().to_owned();
    let mut bound = Vec::new();
    for (param, piece) in params.iter().zip(pieces) {
        match blob_bytes(param) {
            Some(bytes) => {
                let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
                text.push_str(&format!("x'{hex}'"));
            }
            None => {
                text.push('?');
                bound.push(param.clone());
            }
        }
        text.push_str(piece);
    }
    Ok(sb_sqlite::get(db, &text, &bound)?)
}

/// `countOf`: the first column of the first row, as a number.
pub fn count_of(db: &Connection, sql: &str, params: &[Value]) -> Result<f64, ScoreError> {
    let row = get_bound(db, sql, params)?;
    match row.as_ref().and_then(|r| r.iter().next()) {
        Some((_, value)) if !matches!(value, Value::Null) => column_number(value),
        _ => Ok(0.0),
    }
}

/// A table of another shape is a source that could not be read.
#[must_use]
pub fn unreadable(src: &Source, error: &ScoreError) -> String {
    format!(
        "{} could not be read: {}",
        src.shown_path(),
        error.message()
    )
}
