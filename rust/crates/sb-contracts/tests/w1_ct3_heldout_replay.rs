//! Inputs drawn after the port was written (`SB_SEED=88213`), recorded from the original.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod w1_ct3;

#[test]
fn replays_heldout_cases_recorded_from_the_typescript() {
    w1_ct3::fixture("heldout.json");
}
