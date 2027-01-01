//! The updater on scripted git, npm-global and npm-local installs, as
//! `rust/fixtures/sb-app/W10-UPD1/record-updater.ts` recorded it from `AutoUpdater`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod upd_drive;

use std::fs;
use std::path::Path;

use sb_replay::{Case, Outcome, TempDir, assert_replay};

#[test]
fn the_recorded_updater_runs_replay_equal() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W10-UPD1/updater.json");
    let report = assert_replay(&fixture, |case: &Case| {
        let temp = TempDir::new().unwrap();
        let root = sb_log::node_fs::canonicalize(temp.path()).unwrap();
        Outcome::ok(sb_rt::run(upd_drive::run(case.input.clone(), root, false)).unwrap())
    });
    assert!(report.total >= 250, "{report}");
}

/// `fixtures/sb-app/F1-DIFF/record-version.ts`: a remote `version` that is not text.
#[test]
fn a_remote_version_is_handed_out_as_the_manifest_holds_it() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/F1-DIFF/version.json");
    let report = assert_replay(&fixture, |case: &Case| {
        let temp = TempDir::new().unwrap();
        let root = sb_log::node_fs::canonicalize(temp.path()).unwrap();
        Outcome::ok(sb_rt::run(upd_drive::run(case.input.clone(), root, false)).unwrap())
    });
    assert_eq!(report.total, 12, "{report}");
}
