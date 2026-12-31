//! `check-no-logger.ts`: runs in a process whose logger was never made, where the original's
//! `getLogger()` throws. A test binary of its own, because the logger is the process's.
//! `SB_HELD_OUT_ENG2` names a folder with a further recording.
#![allow(clippy::unwrap_used)]

mod eng2_run_support;

use std::path::PathBuf;

#[test]
fn runs_without_a_logger_replay() {
    let name = "check-no-logger.json";
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-engine/W7-ENG2");
    let held_out = std::env::var_os("SB_HELD_OUT_ENG2")
        .map(|folder| PathBuf::from(folder).join(name))
        .filter(|path| sb_replay::exists(path));
    for path in [Some(fixtures.join(name)), held_out].into_iter().flatten() {
        std::thread::spawn(move || eng2_run_support::replay_as_is(&path))
            .join()
            .unwrap();
    }
}
