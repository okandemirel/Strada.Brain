//! The original's recorded scenarios, run against the port.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

#[cfg(unix)]
mod common;

#[cfg(unix)]
use std::path::{Path, PathBuf};

#[cfg(unix)]
use common::World;
#[cfg(unix)]
use sb_js::json::{self, Value};
#[cfg(unix)]
use sb_replay::{Case, Outcome, load_here, replay};

#[cfg(unix)]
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

#[cfg(unix)]
/// macOS has no `/dev/full`, and whether a file may be made there is refused with EPERM (27, where
/// the cases were recorded) or with EACCES (26): this system is asked which.
fn as_this_macos_refuses(case: &mut Case) {
    const RECORDED: &str = "EPERM: operation not permitted, open";
    let refused = std::fs::File::create("/dev/full").unwrap_err();
    if refused.raw_os_error() != Some(libc::EACCES) {
        return;
    }
    let Outcome::Ok(lines) = &case.expect else {
        return;
    };
    let text = json::stringify(lines).unwrap();
    let text = text.replace(RECORDED, "EACCES: permission denied, open");
    case.expect = Outcome::Ok(json::parse(&text).unwrap());
}

#[cfg(unix)] // Recorded on Unix: see RECORD-W10-WIN1.md.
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
        // tar's words and the full device are the system's: the original recorded on macOS.
        let mut cases = load_here(&fixture).unwrap();
        if cfg!(target_os = "macos") {
            cases.iter_mut().for_each(as_this_macos_refuses);
        }
        assert!(!cases.is_empty());
        let report = replay(&cases, run);
        assert!(report.failed == 0, "{}: {report}", fixture.display());
    }
}
