//! The same recorder with another seed, run after the port was written. Its own process: seat
//! endpoints and the logger are the process's, as they were the recorder's.

mod common;
#[path = "common/replay_w3_prv3.rs"]
mod runner;

#[test]
fn the_held_out_cases_replay_equal() {
    runner::run_fixture("heldout.json");
}
