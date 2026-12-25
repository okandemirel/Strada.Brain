//! The cases recorded from the vault and Obsidian tools replayed on the port.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod w6t2_vault_support;

use std::path::Path;

use sb_replay::{Case, Outcome, assert_replay};
use w6t2_vault_support::{describe, get_str, run};

fn outcome(case: &Case) -> Outcome {
    match case.op.as_str() {
        "meta" => Outcome::Ok(describe(&get_str(&case.input, "tool").unwrap())),
        "call" => Outcome::Ok(run(case.input.clone())),
        other => panic!("no op {other}"),
    }
}

fn replay(file: &str) {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-tools/W6-TOOL2/vault"
    );
    let report = assert_replay(&Path::new(dir).join(file), outcome);
    assert!(report.total > 0, "no cases in {file}");
}

#[test]
fn recorded_cases_replay() {
    replay("scenarios.json");
}

/// Seeded random calls drawn after the port was written.
#[test]
fn held_out_cases_replay() {
    replay("heldout.json");
}
