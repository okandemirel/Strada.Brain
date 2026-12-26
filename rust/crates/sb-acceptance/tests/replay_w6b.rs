//! Cases recorded from the originals of the play-through, scope report, requirement ledger and
//! review files (`fixtures/sb-acceptance/W6-ACC4/record-b.ts`): `cases-b.json`, and
//! `heldout-b.json` of another seed, recorded after the port matched. `check-b.json` is the
//! checker's (`check-b.ts`). `SB_HELD_OUT_B` names one more.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

mod w6b;

#[path = "w6b/run.rs"]
mod run;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-acceptance/W6-ACC4")
        .join(name)
}

fn check(path: &Path) {
    let report = sb_replay::assert_replay(path, run::run);
    assert!(report.total > 0);
}

#[test]
fn recorded_cases() {
    check(&fixture("cases-b.json"));
}

#[test]
fn held_out_cases() {
    check(&fixture("heldout-b.json"));
}

#[test]
fn checker_cases() {
    check(&fixture("check-b.json"));
}

#[test]
fn named_held_out_cases() {
    if let Some(path) = std::env::var_os("SB_HELD_OUT_B") {
        check(Path::new(&path));
    }
}
