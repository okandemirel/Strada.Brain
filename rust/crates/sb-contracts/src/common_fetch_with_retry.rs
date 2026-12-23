//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct BackoffInfo {
    pub status: f64,
    pub delay_ms: f64,
    pub rate_limit: Option<crate::common_fetch_with_retry::RateLimitDiagnostics>,
}

#[derive(Clone)]
pub struct RateLimitDiagnostics {
    pub headers: Vec<(String, String)>,
    pub body: String,
}
