//! What the tool throws. `Display` is the message of the original's error.

use sb_contracts::AppError;
use sb_security::security::browser_security::{FetchError, ForbiddenTargetError};

/// A response the policy vetted, in the form `route.fulfill` takes.
pub type VettedDocument = super::host::Fulfillment;

/// A document request whose redirect chain ended on another origin.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error(
    "Navigation to {requested_url} was redirected to another origin ({final_url}); the redirect was not followed under the original origin. Navigate to {final_url} explicitly to continue."
)]
pub struct CrossOriginRedirectError {
    pub requested_url: String,
    pub final_url: String,
}

/// A document request whose redirect chain stayed on the origin but ended on another URL.
/// `document` is that final response; it is absent only when the body could not be buffered.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error(
    "Navigation to {requested_url} was redirected to {final_url}; the body was not delivered under the old URL. Navigate to {final_url} to continue."
)]
pub struct SameOriginRedirectError {
    pub requested_url: String,
    pub final_url: String,
    pub document: Option<VettedDocument>,
}

/// Anything a step of the tool throws.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum BrowserError {
    #[error(transparent)]
    Forbidden(#[from] ForbiddenTargetError),
    #[error(transparent)]
    CrossOrigin(Box<CrossOriginRedirectError>),
    #[error(transparent)]
    SameOrigin(Box<SameOriginRedirectError>),
    #[error("{}", .0.message)]
    Thrown(AppError),
}

impl From<CrossOriginRedirectError> for BrowserError {
    fn from(error: CrossOriginRedirectError) -> Self {
        BrowserError::CrossOrigin(Box::new(error))
    }
}

impl From<SameOriginRedirectError> for BrowserError {
    fn from(error: SameOriginRedirectError) -> Self {
        BrowserError::SameOrigin(Box::new(error))
    }
}

impl From<AppError> for BrowserError {
    fn from(error: AppError) -> Self {
        BrowserError::Thrown(error)
    }
}

impl From<FetchError> for BrowserError {
    fn from(error: FetchError) -> Self {
        match error {
            FetchError::Forbidden(error) => BrowserError::Forbidden(error),
            FetchError::Thrown(error) => BrowserError::Thrown(error),
        }
    }
}

pub(crate) fn thrown(message: impl Into<String>) -> BrowserError {
    BrowserError::Thrown(AppError::new(message))
}
