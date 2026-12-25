//! Cases recorded from the files of unit W1-CT1 (`rust/fixtures/sb-contracts/W1-CT1/record.ts`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod w1_ct1;

#[test]
fn replays_cases_recorded_from_the_typescript() {
    w1_ct1::fixture("cases.json");
}
