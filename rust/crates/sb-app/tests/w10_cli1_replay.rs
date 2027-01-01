//! `strada daemon`, `learning`, `metrics`, `cross-session` and `skill` as the original ran them
//! (`rust/fixtures/sb-app/W10-CLI1/record.ts`): what each wrote, how it left, what it asked the
//! dashboard and what it left behind.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod w10_cli1_world;

use std::path::Path;

use sb_replay::{Case, Outcome, assert_replay};

#[test]
fn the_recorded_runs_of_the_original_replay_equal() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W10-CLI1/cli.json");
    let report = assert_replay(&fixture, |case: &Case| {
        let input = case.input.as_array().unwrap();
        let expected = match &case.expect {
            Outcome::Ok(value) => value.clone(),
            Outcome::Err { .. } => panic!("a case without a result: {}", case.name),
        };
        Outcome::ok(w10_cli1_world::run(input.first().unwrap(), &expected))
    });
    assert_eq!(report.total, 784, "{report}");
}
