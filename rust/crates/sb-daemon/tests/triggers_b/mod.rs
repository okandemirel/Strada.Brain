//! What the trigger test files share: a world with a clock the case sets.

// Each test file uses what it needs.
#![allow(dead_code, clippy::unwrap_used)]

use std::future::Future;

/// Runs one case on the runtime. The clock stands still while anything can run.
pub fn world(case: impl Future<Output = ()> + 'static) {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        case.await;
    })
    .unwrap();
}

/// `vi.setSystemTime`. The runtime's clock only goes forward, so the dates of a case are
/// those of the original 56 years later: the same calendar, weekdays and zone offsets.
pub fn set_time(month: f64, day: f64, hour: f64, minute: f64, second: f64) {
    let at = at(month, day, hour, minute, second);
    let ahead = at - sb_rt::date_now();
    assert!(ahead >= 0.0, "the clock of a case only goes forward");
    sb_rt::pass_virtual_time(ahead as u64);
}

/// A moment of 2082 (the original's 2026) in UTC; `month` counts from 1.
pub fn at(month: f64, day: f64, hour: f64, minute: f64, second: f64) -> f64 {
    sb_js::date::utc_ms(2082.0, month - 1.0, day, hour, minute, second, 0.0)
}
