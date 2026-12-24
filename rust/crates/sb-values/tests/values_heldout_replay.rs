//! Cases recorded from the files of unit W1-VAL (`rust/fixtures/sb-values/record-values.ts`),
//! and the held-out ones made with another seed after the port was written. Each fixture is a
//! test binary of its own: the module state starts as it did in the recording process.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod replay;
mod values;

#[test]
fn replays_held_out_cases_recorded_after_the_port() {
    replay::fixture("values-heldout.json");
}
