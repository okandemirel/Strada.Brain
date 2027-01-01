//! The original's recorded scenarios, run against the port.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
#[cfg(windows)]
#[path = "common/systems_tar.rs"]
mod systems_tar;

use std::path::{Path, PathBuf};

use common::World;
use sb_js::json::{self, Value};
use sb_replay::{Case, Outcome, load_here, replay};

fn run(case: &Case) -> Outcome {
    #[cfg(windows)]
    systems_tar::the_systems_tar_first();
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
    let seen = Value::from(seen);
    Outcome::Ok(if cfg!(windows) {
        without_tar_words(&seen)
    } else {
        seen
    })
}

/// What `tar` itself says is its own: the recording holds GNU tar's words, Windows has bsdtar's.
/// The words of the port before them are still compared.
fn without_tar_words(value: &Value) -> Value {
    const BEFORE: &str = "-C $WORK\n";
    match value {
        Value::String(text) => {
            let text = text.to_string_lossy();
            match text.split_once(BEFORE) {
                Some((head, _)) if head.contains("Command failed: tar ") => {
                    Value::from(format!("{head}{BEFORE}<tar>\n").as_str())
                }
                _ => value.clone(),
            }
        }
        Value::Array(items) => Value::from(items.iter().map(without_tar_words).collect::<Vec<_>>()),
        Value::Object(members) => Value::from(
            members
                .iter()
                .map(|(k, v)| (k.clone(), without_tar_words(v)))
                .collect::<json::Object>(),
        ),
        other => other.clone(),
    }
}

/// On Windows a failed copy through a link that led nowhere leaves the file it made: libuv's
/// `access` says the link exists, so the copy is not taken for a new file, and SQLite there names
/// it by the link, not by what it leads to.
fn as_windows_keeps_the_copy(case: &mut Case) {
    if case.name != "a copy that fails through a link" {
        return;
    }
    let Outcome::Ok(lines) = &case.expect else {
        return;
    };
    let mut lines = lines.as_array().unwrap().to_vec();
    let left = r#"[["aside/x.db","666",{"text":""}]]"#;
    *lines.last_mut().unwrap() = json::parse(left).unwrap();
    case.expect = Outcome::Ok(Value::from(lines));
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

/// Windows says ENOENT, not ENOTDIR, for a path below a file, and `rmSync`'s `force` and
/// `throwIfNoEntry` pass that over: the restore goes on to what comes next. And SQLite does not
/// follow a link there, so a WAL database read through one keeps its `-wal` beside the link.
/// (JSON text of the recording, and of what stands there on Windows.)
fn as_windows_goes_on(case: &mut Case) {
    let (recorded, there): (&[&str], &[&str]) = match case.name.as_str() {
        "random 18" => (
            &[
                r"ENOTDIR: not a directory, lstat '$T/new/memory/web-attachment-blobs/z/.strada-case-probe-$HEX'",
            ],
            &[
                r#"Restore from $T/out refused: 1 unusable source(s) — databases.manifest.json names no directory for root \"  \". Nothing was replaced; every live database still holds what it held before."#,
            ],
        ),
        "random 21" => (
            &[r#"["home/trusted-skills.db","link","$T/project/.strada/memory.db"]"#],
            &[
                r#"["home/trusted-skills.db","link","$T/project/.strada/memory.db"],["home/trusted-skills.db-wal","666",{"text":""}]"#,
            ],
        ),
        "random 60" => (
            &[
                r"ENOTDIR: not a directory, lstat '$T/new/memory/q.db'",
                r#"[["new/memory","666","#,
            ],
            &[
                r"Restore from $T/out failed while staging the replacements: EEXIST: file already exists, mkdir '$T/new/memory'. Nothing was replaced; every live database still holds what it held before.",
                r#"[["new/home","dir","666"],["new/memory","666","#,
            ],
        ),
        _ => return,
    };
    let Outcome::Ok(lines) = &case.expect else {
        return;
    };
    let mut text = json::stringify(lines).unwrap();
    for (recorded, there) in recorded.iter().zip(there) {
        assert_eq!(
            text.matches(recorded).count(),
            1,
            "{}: {recorded}",
            case.name
        );
        text = text.replace(recorded, there);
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
            cases.iter_mut().for_each(as_windows_keeps_the_copy);
            cases.iter_mut().for_each(as_windows_goes_on);
            for case in &mut cases {
                if let Outcome::Ok(lines) = &case.expect {
                    case.expect = Outcome::Ok(without_tar_words(lines));
                }
            }
        }
        assert!(!cases.is_empty());
        let report = replay(&cases, run);
        if report.failed > 0 {
            // The report shows the first difference; every case that differs is named, with its own.
            let differ: Vec<String> = cases
                .iter()
                .filter_map(|case| {
                    let own = replay(std::slice::from_ref(case), run);
                    (own.failed > 0).then(|| format!("{}: {own}", case.name))
                })
                .collect();
            panic!(
                "{}: {report}\ndiffer:\n{}",
                fixture.display(),
                differ.join("\n")
            );
        }
    }
}
