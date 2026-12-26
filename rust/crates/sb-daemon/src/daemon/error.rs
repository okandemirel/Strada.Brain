//! What the daemon core throws; `Display` is the original's message.

use sb_contracts::AppError;
use sb_js::JsError;
use sb_records::daemon::daemon_storage::DaemonStorageError;

#[derive(Debug, thiserror::Error)]
pub enum DaemonError {
    #[error("Trigger '{0}' is already registered")]
    AlreadyRegistered(String),
    #[error(transparent)]
    Storage(#[from] DaemonStorageError),
    #[error("{0}")]
    App(#[from] AppError),
    #[error("{}", .0.message)]
    Js(#[from] JsError),
}

impl From<DaemonError> for AppError {
    fn from(error: DaemonError) -> Self {
        match error {
            DaemonError::Storage(e) => e.into(),
            DaemonError::App(e) => e,
            DaemonError::Js(e) => AppError::new(e.message),
            e @ DaemonError::AlreadyRegistered(_) => AppError::new(e.to_string()),
        }
    }
}
