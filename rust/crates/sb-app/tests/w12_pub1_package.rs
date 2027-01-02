//! `rust/ci/package-native.mjs` as the publish job calls it on Windows: Git Bash answers that
//! `target/release/strada` is there when only `strada.exe` is, so the script is handed the name
//! without its ending.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;
use std::process::Command;

const REPOSITORY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../..");

fn archive(program: &Path, out: &Path) -> bool {
    Command::new("node")
        .arg(Path::new(REPOSITORY).join("rust/ci/package-native.mjs"))
        .arg("archive")
        .arg(program)
        .arg("win32-x64")
        .arg(out)
        .status()
        .unwrap()
        .success()
}

fn only_archive(out: &Path) -> Vec<u8> {
    let entry = fs::read_dir(out).unwrap().next().unwrap().unwrap();
    assert!(
        entry
            .file_name()
            .to_string_lossy()
            .ends_with("-win32-x64.gz")
    );
    fs::read(entry.path()).unwrap()
}

#[test]
fn a_program_named_without_its_ending_is_archived() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("strada.exe"), "the windows program").unwrap();
    let (bare, named) = (temp.path().join("bare"), temp.path().join("named"));

    assert!(archive(&temp.path().join("strada"), &bare));
    assert!(archive(&temp.path().join("strada.exe"), &named));

    assert_eq!(only_archive(&bare), only_archive(&named));
}
