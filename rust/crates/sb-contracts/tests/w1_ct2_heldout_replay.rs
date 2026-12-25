//! Held-out cases recorded from the files of unit W1-CT2 (`rust/fixtures/sb-contracts/W1-CT2/record.ts`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod w1_ct2;

#[test]
fn replays_held_out_cases() {
    w1_ct2::fixture("heldout.json");
}
