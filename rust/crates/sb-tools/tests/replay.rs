//! The cases recorded from `src/agents/tools` replayed on the port.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use sb_replay::{Case, Outcome, assert_replay};

fn run(case: &Case) -> Outcome {
    match case.op.as_str() {
        "meta" => Outcome::ok(common::describe(
            &common::get_str(&case.input, "tool").unwrap(),
        )),
        "call" => {
            let scenario = case.input.clone();
            Outcome::ok(sb_rt::run(async move { common::run(scenario).await }).unwrap())
        }
        other => panic!("no op {other}"),
    }
}

fn replay(file: &str) {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-tools/W6-TOOL1"
    );
    let report = assert_replay(&Path::new(dir).join(file), run);
    assert!(report.total > 0, "no cases in {file}");
}

#[test]
fn recorded_cases_replay() {
    replay("scenarios.json");
}

/// The answers are the file system's own, one that tells `a` from `A`.
#[cfg(target_os = "linux")]
#[test]
fn recorded_cases_of_a_case_telling_disk_replay() {
    replay("scenarios.linux.json");
}

/// Seeded random calls drawn after the port was written.
#[cfg(target_os = "linux")]
#[test]
fn held_out_cases_replay() {
    replay("heldout.json");
}
