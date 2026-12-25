//! Cases recorded from the original (`rust/fixtures/sb-providers/W3-PRV3/record.ts`), run on
//! the port.

mod common;
#[path = "common/replay_w3_prv3.rs"]
mod runner;

#[test]
fn the_recorded_cases_replay_equal() {
    runner::run_fixture("cases.json");
}
