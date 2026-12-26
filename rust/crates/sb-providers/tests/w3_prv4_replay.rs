//! Cases recorded from the original (`rust/fixtures/sb-providers/W3-PRV4/record.ts`), run on the
//! port.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

#[path = "common/replay_w3_prv4.rs"]
mod runner;

#[test]
fn the_recorded_cases_replay_equal() {
    runner::run_fixture("cases.json");
}

#[test]
fn inputs_drawn_after_the_port_replay_equal() {
    runner::run_fixture("heldout.json");
}
