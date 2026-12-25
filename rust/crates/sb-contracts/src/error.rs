use std::future::Future;
use std::pin::Pin;

/// What a promise of a later layer resolves to when it is returned, not awaited.
pub type LocalFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// What a collaborator behind one of the traits threw.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct AppError {
    pub name: String,
    pub message: String,
}

impl AppError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            name: "Error".to_owned(),
            message: message.into(),
        }
    }
}

/// What the functions of this crate throw.
#[derive(Debug, thiserror::Error)]
pub enum ContractError {
    #[error("Invalid phase transition: {from} -> {to}")]
    InvalidPhaseTransition {
        from: &'static str,
        to: &'static str,
    },
    /// The reason keeps the ids as they are; `Display` replaces a lone surrogate.
    #[error("Invalid chain DAG: {0}")]
    InvalidChainDag(sb_js::JsString),
    /// A value too deep for JavaScript's stack.
    #[error(transparent)]
    Js(#[from] sb_js::JsError),
}
