//! Cases recorded from the original by the port's checker
//! (`rust/fixtures/sb-providers/W3-PRV4/record-checker.ts`), run on the port.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

#[path = "common/checker_w3_prv4.rs"]
mod checker;
#[path = "common/replay_w3_prv4.rs"]
#[allow(dead_code)]
mod runner;

#[test]
fn what_the_first_recording_left_out_replays_equal() {
    checker::run_checker("checker.json");
}
