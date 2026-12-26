use sb_contracts::AppError;
use sb_js::JsError;
use sb_log::logger::NotInitialized;

/// What a call here throws. The text is the original's.
#[derive(Debug, Clone, thiserror::Error)]
pub enum SessionError {
    /// A `TypeError` or `RangeError` of the engine.
    #[error("{}", .0.message)]
    Js(JsError),
    /// `getLogger()` before there is a logger.
    #[error("Logger not initialized. Call createLogger() first.")]
    NoLogger,
    /// What a collaborator threw.
    #[error(transparent)]
    Collaborator(#[from] AppError),
    /// A file system call, worded as Node words it.
    #[error("{0}")]
    Fs(String),
}

impl From<JsError> for SessionError {
    fn from(error: JsError) -> Self {
        Self::Js(error)
    }
}

impl From<NotInitialized> for SessionError {
    fn from(_: NotInitialized) -> Self {
        Self::NoLogger
    }
}
