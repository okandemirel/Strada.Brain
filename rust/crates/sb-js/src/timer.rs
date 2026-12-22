//! What `setTimeout` does with its delay.

const TIMEOUT_MAX: f64 = 2_147_483_647.0;

/// The delay Node waits, in milliseconds: anything outside 1 to 2^31-1 (NaN included) is 1.
pub fn timer_delay(ms: f64) -> f64 {
    if (1.0..=TIMEOUT_MAX).contains(&ms) {
        ms
    } else {
        1.0
    }
}
