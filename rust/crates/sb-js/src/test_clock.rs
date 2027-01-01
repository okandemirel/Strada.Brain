//! The moved clock of a test. A test moves the wall clock and the timers of a whole process;
//! without the `test-hooks` feature every function here gives back what it was given.

#[cfg(feature = "test-hooks")]
mod state {
    use std::sync::atomic::{AtomicI64, AtomicU64};

    /// Added to every reading of the wall clock, in milliseconds.
    pub static WALL: AtomicI64 = AtomicI64::new(0);
    /// Added to the time the timers count, in milliseconds.
    pub static TIMERS: AtomicU64 = AtomicU64::new(0);
}

/// A reading of the system's wall clock, as the test wants it seen.
pub fn wall(now: f64) -> f64 {
    #[cfg(feature = "test-hooks")]
    let now = now + state::WALL.load(std::sync::atomic::Ordering::SeqCst) as f64;
    now
}

/// The milliseconds the timers read, moved as the test moved them.
pub fn timers(now: u64) -> u64 {
    #[cfg(feature = "test-hooks")]
    let now = now.saturating_add(state::TIMERS.load(std::sync::atomic::Ordering::SeqCst));
    now
}

/// When the system's timers, which did not move, read `at` of the moved ones.
pub fn unmoved(at: u64) -> u64 {
    #[cfg(feature = "test-hooks")]
    let at = at.saturating_sub(state::TIMERS.load(std::sync::atomic::Ordering::SeqCst));
    at
}

/// From here on [`wall`] adds `wall_offset` and [`timers`] adds `jumped`.
#[cfg(feature = "test-hooks")]
pub fn set(wall_offset: i64, jumped: u64) {
    state::WALL.store(wall_offset, std::sync::atomic::Ordering::SeqCst);
    state::TIMERS.store(jumped, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(feature = "test-hooks")]
pub fn jumped() -> u64 {
    state::TIMERS.load(std::sync::atomic::Ordering::SeqCst)
}
