//! What the original throws out of these modules.

use sb_contracts::AppError;
use sb_js::JsError;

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
