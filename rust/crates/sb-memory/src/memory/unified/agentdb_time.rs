//! `memory/unified/agentdb-time.ts`: the clock the agentdb helpers share.

#[cfg(any(test, feature = "test-hooks"))]
use std::cell::RefCell;

#[cfg(any(test, feature = "test-hooks"))]
type NowFn = Box<dyn Fn() -> f64>;

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static NOW: RefCell<Option<NowFn>> = const { RefCell::new(None) };
}

/// The current time in milliseconds.
pub fn get_now() -> f64 {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(now) = NOW.with(|f| f.borrow().as_ref().map(|f| f())) {
        return now;
    }
    sb_rt::date_now()
}

/// `_setNowFn`.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_now_fn(now: impl Fn() -> f64 + 'static) {
    NOW.with(|f| *f.borrow_mut() = Some(Box::new(now)));
}

/// `_resetNowFn`.
#[cfg(any(test, feature = "test-hooks"))]
pub fn reset_now_fn() {
    NOW.with(|f| *f.borrow_mut() = None);
}
