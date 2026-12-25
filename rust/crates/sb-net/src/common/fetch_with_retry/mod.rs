//! `common/fetch-with-retry.ts`: exponential backoff over transient errors, bounded by a
//! per-provider limiter.

mod body_guard;
mod limiter;
mod quota;
mod retry_policy;
mod util;

pub use crate::net::QuotaExhaustedError;
pub use limiter::configure_provider_concurrency;
#[cfg(any(test, feature = "test-hooks"))]
pub use limiter::reset_provider_concurrency;
#[cfg(any(test, feature = "test-hooks"))]
pub use limiter::set_min_request_interval;
pub use quota::{QUOTA_EXHAUSTED_PHRASE, format_reset_duration, parse_reset_duration_ms};
pub use retry_policy::{
    FetchWithRetryOptions, IsRetryableStatus, fetch_with_retry, retry_http_attempts, sleep,
};
pub use sb_contracts::common::fetch_with_retry::{BackoffInfo, RateLimitDiagnostics};
pub use util::describe_thrown;
