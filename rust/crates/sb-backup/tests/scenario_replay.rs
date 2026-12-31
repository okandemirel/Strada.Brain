//! The original's recorded scenarios, run against the port.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};

use common::World;
use sb_js::json::{self, Value};
use sb_replay::{Case, Outcome, load_here, replay};

fn run(case: &Case) -> Outcome {
    // The umask is the process's: one scenario at a time, and each leaves it as usual.
    let mut world = World::new();
    // The original's restore runs in the scenario's folder: a relative root starts there.
    std::env::set_current_dir(&world.root).unwrap();
    let mut seen = Vec::new();
    let steps = case.input.as_array().unwrap();
    for (at, step) in steps.iter().enumerate() {
        let step = step.as_array().unwrap();
        folder_before_its_link(&world, step, &steps[at + 1..]);
        seen.extend(world.step(step));
    }
    // SAFETY: `umask` cannot fail.
    #[cfg(unix)] // Windows has no umask.
    #[allow(unsafe_code)]
    unsafe {
        libc::umask(0o022);
    }
    Outcome::Ok(Value::from(seen))
}

/// Windows settles at the making of a link whether it is one to a folder, so a folder that a
/// later step writes into is made before the link to it.
fn folder_before_its_link(world: &World, step: &[Value], later: &[Value]) {
    let word = |step: &[Value], i: usize| step.get(i).and_then(Value::as_str).cloned();
    if !cfg!(windows) || word(step, 0) != Some("link".into()) {
        return;
    }
    let target = word(step, 2).unwrap().to_string_lossy();
    let below = format!("{target}/");
    if later.iter().any(|next| {
        word(next.as_array().unwrap(), 1)
            .is_some_and(|path| path.to_string_lossy().starts_with(&below))
    }) {
        std::fs::create_dir_all(world.at(&target)).unwrap();
    }
}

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

/// Windows reports every writable file and folder as 666, whatever it was made with: the
/// recorded trees are read that way there.
fn as_windows_modes(case: &mut Case) {
    let Outcome::Ok(lines) = &case.expect else {
        return;
    };
    let mut text = json::stringify(lines).unwrap();
    for mode in [
        "600", "640", "644", "660", "664", "700", "750", "755", "775",
    ] {
        text = text.replace(&format!(",\"{mode}\""), ",\"666\"");
    }
    case.expect = Outcome::Ok(json::parse(&text).unwrap());
}

/// Left out of the Windows list, for what the recording holds is Unix's: `\` as a letter of a
/// file name, a rename over an open file, `/dev/full`, and ENOTDIR for a path below a file (Windows
/// says ENOENT, which `rmSync`'s `force` passes over).
const UNIX_ONLY: [&str; 4] = [
    "manifest relative climbs by backslash",
    "a database still open",
    "a full disk under the manifest",
    "random 3",
];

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
        if cfg!(windows) {
            cases.retain(|case| !UNIX_ONLY.contains(&case.name.as_str()));
            cases.iter_mut().for_each(as_windows_modes);
        }
        assert!(!cases.is_empty());
        let report = replay(&cases, run);
        if report.failed > 0 {
            // The report shows the first difference; every case that differs is named.
            let differ: Vec<&str> = cases
                .iter()
                .filter(|case| replay(std::slice::from_ref(case), run).failed > 0)
                .map(|case| case.name.as_str())
                .collect();
            panic!("{}: {report}\ndiffer: {differ:?}", fixture.display());
        }
    }
}
