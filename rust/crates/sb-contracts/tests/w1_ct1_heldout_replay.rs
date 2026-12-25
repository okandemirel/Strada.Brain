//! The held-out cases of unit W1-CT1: the recorder with another seed, run after the port was
//! written. A test binary of its own, so that the logger starts as it did when recording.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod w1_ct1;

#[test]
fn replays_held_out_cases_recorded_from_the_typescript() {
    w1_ct1::fixture("heldout.json");
}
