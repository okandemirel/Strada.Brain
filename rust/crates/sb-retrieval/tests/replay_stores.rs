//! Both stores against scenarios recorded from the original
//! (`fixtures/sb-retrieval/W4-RET1/record-stores.ts`). One test: the process has one logger.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;

use common::{list, member, run_scenario};
use sb_replay::Outcome;

#[test]
fn replays_the_recorded_scenarios() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-retrieval/W4-RET1/stores.json");
    sb_replay::assert_replay(&fixture, |case| {
        Outcome::Ok(run_scenario(list(member(&case.input, "steps"))))
    });
}
