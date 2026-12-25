//! What the profile and task stores throw.

use sb_js::{ErrorKind, JsError};
use sb_sqlite::DbError;

#[derive(Debug, Clone, thiserror::Error)]
pub enum StoreError {
    #[error("{}", .0.message())]
    Db(DbError),
    #[error("{}", .0.message)]
    Js(JsError),
    #[error("{0}")]
    Random(String),
}

impl StoreError {
    /// `error.name`.
    pub fn name(&self) -> &str {
        match self {
            StoreError::Db(e) => e.name(),
            StoreError::Js(e) => kind_name(e.kind),
            StoreError::Random(_) => "Error",
        }
    }
}

pub(crate) fn kind_name(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::SyntaxError => "SyntaxError",
        ErrorKind::TypeError => "TypeError",
        ErrorKind::RangeError => "RangeError",
    }
}

impl From<DbError> for StoreError {
    fn from(error: DbError) -> Self {
        StoreError::Db(error)
    }
}

impl From<JsError> for StoreError {
    fn from(error: JsError) -> Self {
        StoreError::Js(error)
    }
}
