//! `strada learning` over rows whose time columns hold text, against the original
//! (`rust/fixtures/sb-goals/W12-DATA1/record-ledger.ts`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod w10_cli1_world;

use std::path::Path;

use sb_replay::{Case, Outcome, assert_replay};

#[test]
fn the_ledger_prints_what_a_time_column_holds() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-goals/W12-DATA1/ledger.json");
    let report = assert_replay(&fixture, |case: &Case| {
        let input = case.input.as_array().unwrap();
        let expected = match &case.expect {
            Outcome::Ok(value) => value.clone(),
            Outcome::Err { .. } => panic!("a case without a result: {}", case.name),
        };
        Outcome::ok(w10_cli1_world::run(input.first().unwrap(), &expected))
    });
    assert_eq!(report.total, 262, "{report}");
}
