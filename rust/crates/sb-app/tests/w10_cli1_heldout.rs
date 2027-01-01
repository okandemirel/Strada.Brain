//! Held-out runs of the original's `daemon`, `learning`, `metrics`, `cross-session` and `skill`
//! commands (`rust/fixtures/sb-app/W10-CLI1/held-out-record.ts`): the inputs of the port's
//! checker, chosen after the port was written and not from its recordings.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod w10_cli1_world;

use std::path::Path;

use sb_replay::{Case, Outcome, load_here, replay};

#[test]
fn the_held_out_runs_of_the_original_replay_equal() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W10-CLI1/held-out.json");
    let mut cases = load_here(&fixture).unwrap();
    assert_eq!(cases.len(), 1133);
    // A stand-in program is a `sh` script, which Windows cannot start.
    cases.retain(|case| cfg!(unix) || !has_programs(&case.input));
    let report = replay(&cases, |case: &Case| {
        let input = case.input.as_array().unwrap();
        let expected = match &case.expect {
            Outcome::Ok(value) => value.clone(),
            Outcome::Err { .. } => panic!("a case without a result: {}", case.name),
        };
        Outcome::ok(w10_cli1_world::run(input.first().unwrap(), &expected))
    });
    assert!(report.failed == 0, "{report}");
}

fn has_programs(input: &sb_js::json::Value) -> bool {
    let setup = input.as_array().and_then(|all| all.first()).unwrap();
    setup.get("programs").is_some()
}
