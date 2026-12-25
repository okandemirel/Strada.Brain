//! `mkdirSync(path, { recursive: true })` where a directory cannot be made, as Node 26.15.0
//! answers it.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use sb_log::node_fs::{make_dirs_with_mode, reason};

fn code(path: &str) -> String {
    match make_dirs_with_mode(Path::new(path), 0o700) {
        Ok(()) => "ok".to_owned(),
        Err(e) => reason(&e).split(':').next().unwrap_or_default().to_owned(),
    }
}

#[test]
fn a_file_or_a_dangling_link_in_the_way_and_the_root() {
    let dir = std::env::temp_dir().join(format!("sb-log-mkdirp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir).expect("a folder");
    let at = |name: &str| format!("{}/{name}", dir.display());
    fs::write(at("f"), "").expect("a file");
    symlink("nowhere", at("dangle")).expect("a link");

    assert_eq!(code(&at("f")), "EEXIST");
    assert_eq!(code(&at("f/a")), "ENOTDIR");
    assert_eq!(code(&at("f/a/b")), "ENOTDIR");
    assert_eq!(code(&at("dangle")), "ENOENT");
    assert_eq!(code(&at("dangle/a")), "ENOENT");
    assert_eq!(code(&at("dangle/a/b")), "ENOENT");
    assert_eq!(code(&at("nope/..")), "ok");
    assert_eq!(code(&at("x/y/z")), "ok");
    assert_eq!(code("/"), "ok");
    fs::remove_dir_all(&dir).expect("removed");
}

/// `/proc` exists and refuses every `mkdir` with `ENOENT`.
#[cfg(target_os = "linux")]
#[test]
fn a_parent_that_exists_and_takes_no_folder_ends_with_enoent() {
    assert_eq!(code("/proc/nope"), "ENOENT");
    assert_eq!(code("/proc/nope/x"), "ENOENT");
    assert_eq!(code("/proc/nope/x/y"), "ENOENT");
    assert_eq!(code("/proc/self/nope/x"), "ENOENT");
}
