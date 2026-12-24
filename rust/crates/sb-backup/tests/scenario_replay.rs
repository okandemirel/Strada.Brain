//! The original's recorded scenarios, run against the port.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};

use common::World;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, load, replay};

fn run(case: &Case) -> Outcome {
    // The umask is the process's: one scenario at a time, and each leaves it as usual.
    let mut world = World::new();
    // The original's restore runs in the scenario's folder: a relative root starts there.
    std::env::set_current_dir(&world.root).unwrap();
    let mut seen = Vec::new();
    for step in case.input.as_array().unwrap() {
        seen.extend(world.step(step.as_array().unwrap()));
    }
    // SAFETY: `umask` cannot fail.
    #[allow(unsafe_code)]
    unsafe {
        libc::umask(0o022);
    }
    Outcome::Ok(Value::from(seen))
}

#[test]
fn every_recorded_scenario_plays_the_same() {
    // Another fixture, for inputs made after the port was written.
    let other = std::env::var_os("SB_BACKUP_FIXTURE").map(PathBuf::from);
    let recorded = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-backup");
    for fixture in other.map_or_else(
        || {
            vec![
                recorded.join("scenarios.json"),
                recorded.join("heldout.json"),
            ]
        },
        |other| vec![other],
    ) {
        let mut cases = load(&fixture).unwrap();
        assert!(!cases.is_empty());
        // tar's words and the full device are the system's: the original recorded on macOS.
        if cfg!(target_os = "macos") {
            for own in load(&recorded.join("scenarios.macos.json")).unwrap() {
                if let Some(case) = cases.iter_mut().find(|case| case.name == own.name) {
                    *case = own;
                }
            }
        }
        let report = replay(&cases, run);
        assert!(report.failed == 0, "{}: {report}", fixture.display());
    }
}
