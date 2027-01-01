//! What the doubles throw: the `Display` is the original's message.

use sb_contracts::AppError;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TestkitError {
    #[error("Expected tool \"{tool}\" to be called, but it wasn't. Called tools: {called}")]
    ToolNotCalled { tool: String, called: String },
    #[error("No message handler registered. Did you call onMessage()?")]
    NoMessageHandler,
    #[error("Expected confirmation to be requested, but none was made")]
    NoConfirmation,
    #[error("Expected confirmation with question containing \"{expected}\", but got: {got}")]
    ConfirmationQuestion { expected: String, got: String },
    #[error("Expected confirmation for chat {expected}, but got confirmations for: {got}")]
    ConfirmationChat { expected: String, got: String },
    #[error("\"{0}\" is not a multi-byte character of the text")]
    NotMultiByte(String),
    /// A golden run that could not be made or did not end.
    #[error("{0}")]
    GoldenRun(String),
}

impl From<TestkitError> for AppError {
    fn from(error: TestkitError) -> Self {
        AppError::new(error.to_string())
    }
}
