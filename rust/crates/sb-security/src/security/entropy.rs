//! The clock and the random source of `auth-hardened.ts` and `communication.ts`: `Date.now()`,
//! `new Date()` and `randomBytes`. Under `test-hooks` a test can put its own in their place.

use crate::Error;

#[cfg(any(test, feature = "test-hooks"))]
pub mod hooks {
    use std::cell::RefCell;

    type Clock = Box<dyn FnMut() -> f64>;
    type Random = Box<dyn FnMut(usize) -> Vec<u8>>;

    thread_local! {
        pub(super) static CLOCK: RefCell<Option<Clock>> = const { RefCell::new(None) };
        pub(super) static RANDOM: RefCell<Option<Random>> = const { RefCell::new(None) };
    }

    /// Every clock read on this thread asks `clock`; `None` gives the real one back.
    pub fn set_clock(clock: Option<Clock>) {
        CLOCK.set(clock);
    }

    /// Every draw on this thread asks `random`; `None` gives the real one back.
    pub fn set_random(random: Option<Random>) {
        RANDOM.set(random);
    }
}

/// `Date.now()`, and the time of `new Date()`.
pub(crate) fn now() -> f64 {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(now) = hooks::CLOCK.with_borrow_mut(|c| c.as_mut().map(|c| c())) {
        return now;
    }
    sb_rt::date_now()
}

/// `randomBytes(size)`.
pub(crate) fn random_bytes(size: usize) -> Result<Vec<u8>, Error> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(bytes) = hooks::RANDOM.with_borrow_mut(|r| r.as_mut().map(|r| r(size))) {
        return Ok(bytes);
    }
    let mut bytes = vec![0_u8; size];
    openssl::rand::rand_bytes(&mut bytes)?;
    Ok(bytes)
}
