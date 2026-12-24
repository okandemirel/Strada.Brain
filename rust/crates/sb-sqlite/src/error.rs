//! What a better-sqlite3 call throws: the name, message and code of the JavaScript error.

use std::fmt;

use crate::code_names::code_name;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DbError {
    /// `SqliteError`: SQLite refused. `code` is the name of the extended result code.
    Sqlite { code: String, message: String },
    /// A `TypeError` of the binding layer.
    Type(String),
    /// A `RangeError` of the binding layer.
    Range(String),
    /// A Node system error: `name` is `Error`, `code` is the errno name.
    System { code: String, message: String },
    /// Node's `ERR_INVALID_ARG_VALUE`, a `TypeError`.
    InvalidArgValue(String),
    /// Any other `Error`.
    Error(String),
}

impl DbError {
    /// `error.name`.
    pub fn name(&self) -> &'static str {
        match self {
            DbError::Sqlite { .. } => "SqliteError",
            DbError::Type(_) | DbError::InvalidArgValue(_) => "TypeError",
            DbError::Range(_) => "RangeError",
            DbError::System { .. } | DbError::Error(_) => "Error",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            DbError::Sqlite { message, .. } | DbError::System { message, .. } => message,
            DbError::Type(m)
            | DbError::Range(m)
            | DbError::InvalidArgValue(m)
            | DbError::Error(m) => m,
        }
    }

    pub fn code(&self) -> Option<&str> {
        match self {
            DbError::Sqlite { code, .. } | DbError::System { code, .. } => Some(code),
            DbError::InvalidArgValue(_) => Some("ERR_INVALID_ARG_VALUE"),
            _ => None,
        }
    }
}

impl DbError {
    /// What Node's `fs` throws for a path with a NUL in it, before it asks the system.
    /// `argument` is what Node calls the parameter.
    pub fn null_byte_path(argument: &str, path: &str) -> Self {
        const SHOWN: i64 = 128;
        let mut given = sb_js::inspect_str(path);
        if sb_js::len16(&given) > SHOWN as usize {
            given = format!("{}...", sb_js::slice16(&given, 0, Some(SHOWN)));
        }
        DbError::InvalidArgValue(format!(
            "The argument '{argument}' must be a string, Uint8Array, or URL without null bytes. \
             Received {given}"
        ))
    }

    /// What Node throws when the file system refuses: `ENOENT: ..., <syscall> '<paths>'`.
    pub fn system(error: &std::io::Error, syscall_and_paths: &str) -> Self {
        let reason = sb_log::node_fs::reason(error);
        DbError::System {
            code: reason.split(':').next().unwrap_or_default().to_owned(),
            message: format!("{reason}, {syscall_and_paths}"),
        }
    }
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for DbError {}

impl From<rusqlite::Error> for DbError {
    fn from(error: rusqlite::Error) -> Self {
        let sqlite = |code: i32, message: Option<String>| DbError::Sqlite {
            code: code_name(code),
            message: message.unwrap_or_else(|| rusqlite::ffi::code_to_str(code).to_owned()),
        };
        match error {
            rusqlite::Error::SqliteFailure(e, message) => sqlite(e.extended_code, message),
            rusqlite::Error::SqlInputError { error, msg, .. } => {
                sqlite(error.extended_code, Some(msg))
            }
            rusqlite::Error::MultipleStatement => DbError::Range(
                "The supplied SQL string contains more than one statement".to_owned(),
            ),
            other => DbError::Error(other.to_string()),
        }
    }
}
