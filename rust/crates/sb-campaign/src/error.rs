//! What the original throws out of these modules.

use sb_acceptance::campaign::campaign_storage::StorageError;
use sb_contracts::AppError;
use sb_js::JsError;
use sb_sqlite::DbError;

#[derive(Clone, Debug, thiserror::Error)]
pub enum Error {
    /// A pattern that ran out of V8's backtracking stack, and the reader's own `RangeError`s.
    #[error(transparent)]
    Js(#[from] JsError),
    /// `extractDocumentText` of an attachment.
    #[error(transparent)]
    Document(std::rc::Rc<sb_tools::error::Error>),
    /// A provider call, or a `new Error(...)` of the planner.
    #[error("{}", .0.message)]
    App(AppError),
}

impl From<sb_tools::error::Error> for Error {
    fn from(err: sb_tools::error::Error) -> Self {
        Error::Document(std::rc::Rc::new(err))
    }
}

impl From<AppError> for Error {
    fn from(err: AppError) -> Self {
        Error::App(err)
    }
}

impl Error {
    /// `new Error(message)`.
    pub fn new(message: impl Into<String>) -> Self {
        Error::App(AppError::new(message))
    }
}

impl From<StorageError> for Error {
    fn from(err: StorageError) -> Self {
        Error::App(match err {
            StorageError::Db(db) => db_error(db),
            StorageError::Refused(message) => AppError::new(message),
        })
    }
}

/// What better-sqlite3 throws.
fn db_error(err: DbError) -> AppError {
    let message = err.to_string();
    let mut app = AppError::new(message);
    match err {
        DbError::Sqlite { code, .. } => {
            app.name = "SqliteError".to_owned();
            app.code = Some(code);
        }
        DbError::Type(_) | DbError::InvalidArgValue(_) => app.name = "TypeError".to_owned(),
        DbError::Range(_) => app.name = "RangeError".to_owned(),
        DbError::System { code, .. } => app.code = Some(code),
        DbError::Error(_) => {}
    }
    app
}

impl Error {
    /// The thrown value as the contracts carry it.
    pub(crate) fn into_app(self) -> AppError {
        match self {
            Error::App(app) => app,
            Error::Js(js) => {
                let mut app = AppError::new(js.message.clone());
                app.name = format!("{:?}", js.kind);
                app
            }
            other => AppError::new(other.to_string()),
        }
    }

    /// `error.message`.
    pub(crate) fn message(&self) -> String {
        match self {
            Error::App(app) => app.message.clone(),
            other => other.to_string(),
        }
    }

    /// `String(error)`.
    pub(crate) fn display_name(&self) -> String {
        match self {
            Error::App(app) if app.message.is_empty() => app.name.clone(),
            Error::App(app) => format!("{}: {}", app.name, app.message),
            other => format!("Error: {other}"),
        }
    }
}
