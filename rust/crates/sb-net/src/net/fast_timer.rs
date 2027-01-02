//! undici's timer for the limits of a request (`lib/util/timers.js`): it counts ticks of 499 ms,
//! each for no more than that, however late it comes. After a leap of the clock a limit still
//! has as many ticks to go.

use std::cell::Cell;

use sb_rt::{TimerHandle, set_interval};

const TICK_MS: f64 = 499.0;

/// Cleared when dropped.
pub(super) struct FastTimer(TimerHandle);

impl Drop for FastTimer {
    fn drop(&mut self) {
        self.0.clear();
    }
}

/// `setFastTimeout`: the first tick starts the count, from the tick before it.
#[must_use]
pub(super) fn set_fast_timeout(ms: f64, callback: impl FnOnce() + 'static) -> FastTimer {
    let (passed, callback) = (Cell::new(0.0), Cell::new(Some(callback)));
    FastTimer(set_interval(TICK_MS, move || {
        passed.set(passed.get() + TICK_MS);
        if passed.get() >= ms
            && let Some(callback) = callback.take()
        {
            callback();
        }
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::rc::Rc;

    use super::*;

    /// undici 8 under a clock that leaps by 400 s: 602 ticks, of which the leap is one.
    #[test]
    fn a_leap_of_the_clock_is_one_tick() {
        sb_rt::run(async {
            sb_rt::use_virtual_time();
            let late = Rc::new(Cell::new(false));
            let seen = late.clone();
            let timer = set_fast_timeout(300_000.0, move || seen.set(true));
            sb_rt::pass_virtual_time(400_000);
            sb_rt::sleep(600.0 * TICK_MS + 1.0).await;
            assert!(!late.get());
            sb_rt::sleep(TICK_MS).await;
            assert!(late.get());
            drop(timer);
        })
        .unwrap();
    }
}
