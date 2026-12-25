//! The backoff declarations of `common/fetch-with-retry.ts`.

#[derive(Clone, Debug, PartialEq)]
pub struct RateLimitDiagnostics {
    /// In the order the response's headers were read.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BackoffInfo {
    pub status: f64,
    pub delay_ms: f64,
    pub rate_limit: Option<RateLimitDiagnostics>,
}
