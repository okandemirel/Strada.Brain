//! What the unit's checker found: the cases of
//! `rust/fixtures/sb-providers/W3-PRV5/record-checker.ts`.

mod common;
#[path = "common/replay_w3_prv5.rs"]
mod runner;

#[test]
fn the_checkers_cases_replay_equal() {
    runner::run_fixture("checker.json");
}
