//! The stored form of the fixtures: nothing over the limit lies there unpacked, `node/pack.mjs`
//! packs the same bytes to the same file, and the loader reads what it packs. Needs `node` with
//! zstd in `node:zlib`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use sb_replay::{PACK_OVER, TempDir};

fn walk(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            walk(&entry.path(), found);
        } else {
            found.push(entry.path());
        }
    }
}

/// The files that do not lie there in the form their size asks for.
fn misplaced(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    walk(root, &mut files);
    let mut wrong = Vec::new();
    for file in files {
        let name = file.to_string_lossy().into_owned();
        if name.ends_with(".json") {
            if std::fs::metadata(&file).unwrap().len() > PACK_OVER {
                wrong.push(format!("{name}: over the limit and not packed"));
            }
        } else if let Some(plain) = name.strip_suffix(".zst") {
            if !plain.ends_with(".json") {
                wrong.push(format!("{name}: only a .json is packed"));
            } else if Path::new(plain).exists() {
                wrong.push(format!("{name}: both forms are there"));
            } else if sb_replay::read(Path::new(plain)).unwrap().len() as u64 <= PACK_OVER {
                wrong.push(format!("{name}: small enough to stay text"));
            }
        }
    }
    wrong
}

#[test]
fn every_fixture_lies_there_in_the_form_its_size_asks_for() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let wrong = misplaced(&fixtures);
    assert!(
        wrong.is_empty(),
        "run `node rust/crates/sb-replay/node/pack.mjs`:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn a_fixture_over_the_limit_that_lies_there_unpacked_is_found() {
    let folder = TempDir::new().unwrap();
    let root = PathBuf::from(folder.path());
    let root = root.as_path();
    let limit = usize::try_from(PACK_OVER).unwrap();
    std::fs::write(root.join("at.json"), vec![b' '; limit]).unwrap();
    assert!(misplaced(root).is_empty());
    std::fs::write(root.join("over.json"), vec![b' '; limit + 1]).unwrap();
    assert_eq!(misplaced(root).len(), 1, "{:?}", misplaced(root));
}

fn pack(path: &Path) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("node/pack.mjs");
    let run = Command::new("node").arg(script).arg(path).output().unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn packing_is_the_same_twice_and_the_loader_reads_it() {
    let folder = TempDir::new().unwrap();
    let root = PathBuf::from(folder.path());
    let root = root.as_path();
    let limit = usize::try_from(PACK_OVER).unwrap();
    let case = r#"{"name":"a","op":"f","in":1,"ok":2}"#;
    let text = |length: usize| {
        let lead = format!(r#"{{"unit":"u","cases":[{case}]}}"#);
        let spaces = length - lead.chars().count();
        lead + &" ".repeat(spaces)
    };
    let (small, large) = (root.join("small.json"), root.join("large.json"));
    std::fs::write(&small, text(limit)).unwrap();
    std::fs::write(&large, text(limit + 1)).unwrap();
    pack(root);
    assert!(small.exists() && !large.exists());
    let first = std::fs::read(root.join("large.json.zst")).unwrap();
    assert_eq!(
        sb_replay::read_to_string(&large).unwrap(),
        text(limit + 1),
        "the bytes came back"
    );
    assert_eq!(sb_replay::load(&large).unwrap().len(), 1);
    assert!(sb_replay::exists(&large) && sb_replay::exists(&small));
    assert_eq!(
        sb_replay::list(root).unwrap(),
        [large.clone(), small.clone()]
    );

    // A writer that left the plain form again: it wins, and packs to the same file.
    std::fs::write(&large, text(limit + 1)).unwrap();
    assert!(sb_replay::read(&large).is_err(), "both forms are there");
    pack(root);
    assert!(!large.exists());
    assert_eq!(std::fs::read(root.join("large.json.zst")).unwrap(), first);

    // Named by its packed file, as a shell completes it; and one that became small is text again.
    pack(&root.join("large.json.zst"));
    assert_eq!(std::fs::read(root.join("large.json.zst")).unwrap(), first);
    std::fs::write(&large, text(limit)).unwrap();
    pack(root);
    assert!(large.exists() && !root.join("large.json.zst").exists());
}

/// `pack.mjs` reached through a link (`/tmp` of macOS is one) packs, rather than doing nothing.
#[cfg(unix)]
#[test]
fn the_pack_command_works_through_a_link() {
    let folder = TempDir::new().unwrap();
    let root = PathBuf::from(folder.path());
    let node = Path::new(env!("CARGO_MANIFEST_DIR")).join("node");
    std::os::unix::fs::symlink(node, root.join("linked")).unwrap();
    let large = root.join("large.json");
    std::fs::write(&large, vec![b' '; usize::try_from(PACK_OVER).unwrap() + 1]).unwrap();
    let run = Command::new("node")
        .arg(root.join("linked/pack.mjs"))
        .arg(&large)
        .output()
        .unwrap();
    assert!(run.status.success());
    assert!(!large.exists() && root.join("large.json.zst").exists());
}

/// A fixture that lies there packed is recorded again: the new recording replaces it, in the form
/// its size asks for, with its keys escaped.
#[cfg(unix)]
#[test]
fn recording_again_replaces_the_packed_fixture() {
    let folder = TempDir::new().unwrap();
    let root = PathBuf::from(folder.path());
    let node = Path::new(env!("CARGO_MANIFEST_DIR")).join("node");
    let script = root.join("script.mjs");
    let out = root.join("cases.json");
    let packed = root.join("cases.json.zst");
    let record = |count: usize| {
        // The key is built from two pieces: none may stand in a committed file.
        let body = format!(
            r#"import {{ recorder }} from "{}/recorder.mjs";
const r = recorder("again");
for (let i = 0; i < {count}; i++) r.case("c" + i, "f", "sk-" + "abcdefghijklmnopqrstuvwxyz0123456789", () => i);
r.write();
"#,
            node.display()
        );
        std::fs::write(&script, body).unwrap();
        let run = Command::new("node")
            .arg(node.join("record.mjs"))
            .args([&script, &out])
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        let text = sb_replay::read_to_string(&out).unwrap();
        assert!(
            !text.contains(concat!("sk-", "abcdef")),
            "a key in one piece"
        );
        assert_eq!(sb_replay::load(&out).unwrap().len(), count);
    };
    record(3000);
    assert!(packed.exists() && !out.exists());
    record(2500);
    assert!(packed.exists() && !out.exists());
    record(3);
    assert!(out.exists() && !packed.exists());
}
