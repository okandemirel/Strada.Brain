//! What the task and metrics stores throw.

use sb_js::{ErrorKind, JsError};
use sb_sqlite::DbError;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{0}")]
    Db(#[from] DbError),
    /// A `JSON.parse`, a `JSON.stringify` or a member read the original leaves unguarded.
    #[error("{}", .0.message)]
    Js(#[from] JsError),
}

impl StoreError {
    /// `error.name`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Db(e) => e.name(),
            Self::Js(e) => match e.kind {
                ErrorKind::SyntaxError => "SyntaxError",
                ErrorKind::TypeError => "TypeError",
                ErrorKind::RangeError => "RangeError",
            },
        }
    }
}

pub(crate) fn type_error(message: &str) -> StoreError {
    StoreError::Js(JsError {
        kind: ErrorKind::TypeError,
        message: message.to_owned(),
    })
}
