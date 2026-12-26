use std::future::Future;
use std::pin::Pin;

use crate::agents::providers::provider_core_interface::TokenUsage;

/// What a promise of a later layer resolves to when it is returned, not awaited.
pub type LocalFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// What a collaborator behind one of the traits threw.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct AppError {
    pub name: String,
    pub message: String,
    /// The `code` of the error, as `SqliteError` and Node's system errors have one.
    pub code: Option<String>,
    /// The `usage` and `usageBy` a fallback chain hangs on the error it throws.
    pub spend: Option<Box<CarriedUsage>>,
    /// What the original tells from the error's class or from a property `message` does not hold.
    pub class: Option<ErrorClass>,
}

/// The class of a thrown error, where a catcher asks `instanceof` or reads `status`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ErrorClass {
    /// `QuotaExhaustedError`, with its `retryAfterMs`.
    QuotaExhausted { retry_after_ms: f64 },
    /// `FirstResponseTimeoutError`.
    FirstResponseTimeout,
    /// `RateLimitedError`.
    RateLimited,
    /// An SDK error that carries its HTTP status as a number.
    ApiStatus(f64),
    /// A `DOMException`, whose `code` is a number where [`AppError::code`] holds a string.
    DomException { code: f64 },
    /// A REST error a catcher reads `status` and `retryAfter` from.
    HttpStatus {
        status: f64,
        retry_after_ms: Option<f64>,
    },
}

// Never compared for identity, as with the counts above.
impl Eq for ErrorClass {}

/// One chain member's share of the spend that did not become the answer (`lost-usage.ts`).
#[derive(Clone, Debug, PartialEq)]
pub struct LostUsagePart {
    pub provider: String,
    pub model: Option<String>,
    pub usage: TokenUsage,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CarriedUsage {
    pub usage: Option<TokenUsage>,
    pub usage_by: Vec<LostUsagePart>,
}

// The counts are never compared for identity; `AppError` keeps the `Eq` it had.
impl Eq for CarriedUsage {}

impl AppError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            name: "Error".to_owned(),
            message: message.into(),
            code: None,
            spend: None,
            class: None,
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
