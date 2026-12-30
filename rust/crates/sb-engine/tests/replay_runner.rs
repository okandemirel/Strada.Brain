//! Replays `W7-ENG1/runner.ts`: whole runs of the runner over the real control plane and model
//! gateway, with a scripted port. Every call into the port and every bus event, on its round of
//! the driver and microtask turn. `SB_HELD_OUT_ENG1` names a folder with further recordings.
#![allow(clippy::unwrap_used)]

mod common_runner;

use std::cell::Cell;
use std::path::PathBuf;

use common_runner::play;
use sb_replay::{Outcome, assert_replay};

#[test]
fn runner_worlds_replay() {
    let dir = tempfile::tempdir().unwrap();
    // The lines are read from the ring; nothing needs to reach the console.
    sb_log::logger::create_logger_with_console(
        "debug",
        &dir.path().join("runner.log").to_string_lossy(),
        Box::new(std::io::sink()),
    )
    .unwrap();
    let mut paths = vec![
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-engine/W7-ENG1/runner.json"),
    ];
    if let Some(dir) = std::env::var_os("SB_HELD_OUT_ENG1") {
        paths.push(PathBuf::from(dir).join("runner.json"));
    }
    let marks = Cell::new(0);
    for path in paths {
        let report = assert_replay(&path, |case| {
            marks.set(marks.get() + 1);
            let mark = format!("trace mark {}", marks.get());
            Outcome::Ok(sb_rt::run(play(case.input.clone(), mark)).unwrap())
        });
        println!("{}: {report}", path.display());
    }
}
