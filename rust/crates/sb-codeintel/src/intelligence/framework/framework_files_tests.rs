//! `remove_dir` on a folder whose content may not be removed. The expected text is what
//! Node 26.15.0's `rmSync(path, { recursive: true, force: true })` says for the same tree,
//! recorded once as a user that is not root: it names the folder it was given.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

use super::remove_dir;

#[test]
fn a_file_that_may_not_be_removed_is_named_by_the_folder_asked_for() {
    let tmp = sb_replay::TempDir::new().unwrap();
    let locked = tmp.join("locked");
    let inner = format!("{locked}/inner");
    fs::create_dir_all(&inner).unwrap();
    fs::write(format!("{inner}/f"), "x").unwrap();
    if fs::metadata(&inner).unwrap().uid() == 0 {
        eprintln!("skipped: root may remove from a folder without write permission");
        return;
    }
    fs::set_permissions(&inner, fs::Permissions::from_mode(0o555)).unwrap();
    let said = remove_dir(&inner).map_err(|error| error.message);
    fs::set_permissions(&inner, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(said, Err(format!("EACCES, Permission denied: '{inner}'")));
}
