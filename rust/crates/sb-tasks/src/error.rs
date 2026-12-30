//! What the task system throws.

use sb_contracts::AppError;
use sb_goals::goals::goal_storage::StorageError;
use sb_records::store_error::StoreError;
use sb_sqlite::DbError;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Store(#[from] StoreError),
    #[error("{0}")]
    Db(#[from] DbError),
    #[error("{0}")]
    Goal(#[from] StorageError),
    /// What a listener or a collaborator behind a trait threw.
    #[error("{0}")]
    Thrown(#[from] AppError),
    /// No random bytes for a task id.
    #[error("{0}")]
    Id(String),
}

impl Error {
    /// The `Error` object a caller of a trait catches.
    pub fn into_app(self) -> AppError {
        match self {
            Self::Thrown(error) => error,
            Self::Store(error) => AppError {
                name: error.name().to_owned(),
                ..AppError::new(error.to_string())
            },
            Self::Db(error) => AppError {
                name: error.name().to_owned(),
                code: error.code().map(str::to_owned),
                ..AppError::new(error.message())
            },
            Self::Goal(error) => AppError::new(error.to_string()),
            Self::Id(error) => AppError::new(error),
        }
    }

    /// `err instanceof Error ? err.message : String(err)`.
    pub fn message(&self) -> String {
        match self {
            Self::Thrown(error) => error.message.clone(),
            other => other.to_string(),
        }
    }

    /// `String(error)`.
    pub fn text(self) -> String {
        error_text(&self.into_app())
    }
}

/// `String(error)` of an `Error`.
pub fn error_text(error: &AppError) -> String {
    match (error.name.is_empty(), error.message.is_empty()) {
        (true, _) => error.message.clone(),
        (false, true) => error.name.clone(),
        (false, false) => format!("{}: {}", error.name, error.message),
    }
}
