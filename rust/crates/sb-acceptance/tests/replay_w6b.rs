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

/// Cases whose recorded answer is Linux's: there `saves\\slot.bin` is one name and names no file,
/// and `path.win32` resolves `/` against a working directory that has no drive.
const LINUX_ONLY: &[(&str, &str)] = &[
    ("cases-b.json", "verdict 30"),
    ("cases-b.json", "verdict 66"),
    ("heldout-b.json", "verdict 57"),
    ("heldout-b.json", "verdict 129"),
    ("heldout-b.json", "paths 32"),
];

fn check(path: &Path) {
    let mut cases = sb_replay::load_here(path).unwrap();
    if cfg!(windows) {
        let file = path.file_name().unwrap().to_string_lossy();
        cases.retain(|case| !LINUX_ONLY.contains(&(&file, case.name.as_str())));
    }
    assert!(!cases.is_empty());
    let report = sb_replay::replay(&cases, run::run);
    assert_eq!(report.failed, 0, "{}: {report}", path.display());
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
