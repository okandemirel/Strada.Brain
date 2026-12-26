//! What this crate takes from the process: the clock. Tests may pin it.

/// `Date.now()`.
pub(crate) fn date_now() -> f64 {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(now) = test_hooks::pinned_now() {
        return now;
    }
    sb_rt::date_now()
}

#[cfg(any(test, feature = "test-hooks"))]
pub mod test_hooks {
    use std::cell::Cell;

    thread_local! {
        static NOW: Cell<Option<f64>> = const { Cell::new(None) };
    }

    /// Holds `Date.now()` of this thread at `now`.
    pub fn set_now(now: Option<f64>) {
        NOW.set(now);
    }

    pub(super) fn pinned_now() -> Option<f64> {
        NOW.get()
    }
}
