use sb_js::JsError;

/// What a call of this crate threw. The text is the original error's message.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PromptError {
    #[error("{}", .0.message)]
    Js(#[from] JsError),
    /// A collaborator (a store, a resolver, the memory manager) threw.
    #[error("{0}")]
    Thrown(String),
    /// `toISOString` of a date outside the range.
    #[error("Invalid time value")]
    InvalidTime,
}
