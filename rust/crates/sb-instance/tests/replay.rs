//! What was recorded from the TypeScript original, replayed.

#[path = "common/calls.rs"]
mod calls;
mod common;

use std::path::Path;

use sb_replay::{Case, Outcome, assert_replay};

fn run(case: &Case) -> Outcome {
    match case.op.as_str() {
        "scenario" => Outcome::Ok(common::scenario(&case.input)),
        "exchange" => Outcome::Ok(calls::exchange(&case.input)),
        "stop" => Outcome::Ok(calls::stop(&case.input)),
        op => calls::pure(op, &case.input),
    }
}

fn replay(name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-instance")
        .join(name);
    assert_replay(&path, run);
}

#[test]
fn the_recorded_cases_replay_equal() {
    replay("cases.json");
}
