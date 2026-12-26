//! `rejudge` cases that replay stored verdicts (`cases-b-rejudge.json`): they read the stored
//! input with the campaign codec.

#![allow(clippy::unwrap_used)]

mod w6b;

#[path = "w6b/run.rs"]
mod run;

#[test]
#[ignore = "needs codec::decode_green_input"]
fn stored_verdict_cases() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-acceptance/W6-ACC4/cases-b-rejudge.json");
    assert!(sb_replay::assert_replay(&path, run::run).total > 0);
}
