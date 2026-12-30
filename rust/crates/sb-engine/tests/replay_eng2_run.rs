//! Replays `W7-ENG2/run.ts`: whole runs of the real runner over the real engine port.
//! `SB_HELD_OUT_ENG2` names a folder with further recordings.
#![allow(clippy::unwrap_used)]

mod eng2_run_support;

use std::path::PathBuf;

#[test]
fn whole_runs_replay() {
    let mut paths = vec![
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-engine/W7-ENG2/run.json"),
    ];
    if let Some(dir) = std::env::var_os("SB_HELD_OUT_ENG2") {
        paths.push(PathBuf::from(dir).join("run.json"));
    }
    for path in paths {
        std::thread::spawn(move || eng2_run_support::replay(&path))
            .join()
            .unwrap();
    }
}
