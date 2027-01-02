//! The moved clock of a test. A test moves the wall clock and the timers of a whole process;
//! without the `test-hooks` feature every function here gives back what it was given.

#[cfg(feature = "test-hooks")]
mod state {
    use std::sync::atomic::{AtomicI64, AtomicU64, Ordering::SeqCst};

    /// Added to every reading of the wall clock, in milliseconds.
    pub static WALL: AtomicI64 = AtomicI64::new(0);
    /// Added to the time the timers count, in milliseconds.
    pub static TIMERS: AtomicU64 = AtomicU64::new(0);
    /// The bits of the rate the clocks run at, and zero for the real one.
    pub static RATE: AtomicU64 = AtomicU64::new(0);
    /// The system's wall clock when the rate was set.
    pub static SINCE: AtomicI64 = AtomicI64::new(0);

    pub fn rate() -> f64 {
        match RATE.load(SeqCst) {
            0 => 1.0,
            bits => f64::from_bits(bits),
        }
    }
}

/// A reading of the system's wall clock, as the test wants it seen.
pub fn wall(now: f64) -> f64 {
    #[cfg(feature = "test-hooks")]
    let now = {
        use std::sync::atomic::Ordering::SeqCst;
        let since = state::SINCE.load(SeqCst) as f64;
        let run = match state::rate() {
            rate if rate < 1.0 => (since + (now - since) * rate).floor(),
            _ => now,
        };
        run + state::WALL.load(SeqCst) as f64
    };
    now
}

/// The milliseconds the timers read, moved as the test moved them.
pub fn timers(now: u64) -> u64 {
    #[cfg(feature = "test-hooks")]
    let now = ((now as f64 * state::rate()) as u64)
        .saturating_add(state::TIMERS.load(std::sync::atomic::Ordering::SeqCst));
    now
}

/// When the system's timers, which did not move, read `at` of the moved ones.
pub fn unmoved(at: u64) -> u64 {
    #[cfg(feature = "test-hooks")]
    let at = (at.saturating_sub(state::TIMERS.load(std::sync::atomic::Ordering::SeqCst)) as f64
        / state::rate())
    .ceil() as u64;
    at
}

/// From here on [`wall`] adds `wall_offset` and [`timers`] adds `jumped`.
#[cfg(feature = "test-hooks")]
pub fn set(wall_offset: i64, jumped: u64) {
    state::WALL.store(wall_offset, std::sync::atomic::Ordering::SeqCst);
    state::TIMERS.store(jumped, std::sync::atomic::Ordering::SeqCst);
}

/// From `since` of the system's wall clock the moved clocks run at `rate`, at most the real one:
/// a loaded machine does as much in a moved second as an idle one.
#[cfg(feature = "test-hooks")]
pub fn slow_to(rate: f64, since: i64) {
    state::SINCE.store(since, std::sync::atomic::Ordering::SeqCst);
    state::RATE.store(rate.to_bits(), std::sync::atomic::Ordering::SeqCst);
}
