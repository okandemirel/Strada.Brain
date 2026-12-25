//! Every failure the original throws here; `Display` is its message.

use sb_contracts::AppError;
use sb_proc::host::ErrorCode;
use sb_rt::common::rename::FsError;

#[derive(Clone, Debug, thiserror::Error)]
pub enum Error {
    /// `changeReviewDir` of an id that would leave the review root.
    #[error("Not a change review id: {0}")]
    NotAReviewId(String),
    /// A system call, worded as Node words it.
    #[error("{0}")]
    Fs(#[from] FsError),
    /// What an injected command runner rejected with.
    #[error("{}", .0.message)]
    Command(AppError),
    /// `execFile` of git: a failed exit (`code` is the status), or a call that did not start.
    #[error("{message}")]
    Git { message: String, code: ErrorCode },
    /// A regular expression that ran out of stack.
    #[error("{}", .0.message)]
    Js(#[from] sb_js::JsError),
    /// `getLogger()` before there is one.
    #[error("{0}")]
    Logger(String),
    /// A message the original throws as a plain `Error`.
    #[error("{0}")]
    Message(String),
}

impl From<AppError> for Error {
    fn from(error: AppError) -> Self {
        Error::Command(error)
    }
}

impl From<sb_log::logger::NotInitialized> for Error {
    fn from(error: sb_log::logger::NotInitialized) -> Self {
        Error::Logger(error.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
