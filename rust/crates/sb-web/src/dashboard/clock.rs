//! `Date.now()` as the routes that limit by time read it.

/// The time, or the one a replay has set.
pub(super) fn now() -> f64 {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(now) = super::test_hooks::clock() {
        return now;
    }
    sb_rt::date_now()
}
