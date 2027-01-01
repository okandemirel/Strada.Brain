//! `tests/clean-checkout.test.ts`, "runtime entries": what counts as the runtime's own in a
//! folder, and what of it is new.
#![allow(clippy::unwrap_used)]

use std::fs::{create_dir, create_dir_all, write};
use std::path::Path;

use sb_testkit::tests::helpers::checkout_runtime_entries::{
    new_runtime_entries, runtime_entries_in,
};

#[test]
fn are_the_strada_entries_at_the_top_of_a_directory_and_everything_inside_them() {
    let folder = sb_replay::TempDir::new().unwrap();
    let path = folder.path();
    let dir = Path::new(&path);
    create_dir_all(dir.join(".strada/vault")).unwrap();
    write(dir.join(".strada/vault/index.db"), "").unwrap();
    write(dir.join(".strada-update.lock"), "").unwrap();
    create_dir_all(dir.join("src/.strada")).unwrap();
    write(dir.join("notes.txt"), "").unwrap();
    let found: Vec<String> = runtime_entries_in(dir).unwrap().into_iter().collect();
    assert_eq!(
        found,
        [
            ".strada",
            ".strada-update.lock",
            ".strada/vault",
            ".strada/vault/index.db"
        ]
    );
    assert!(runtime_entries_in(&dir.join("missing")).unwrap().is_empty());
}

#[test]
fn that_are_new_are_named_by_their_deepest_path_and_an_entry_already_there_is_not_new() {
    let folder = sb_replay::TempDir::new().unwrap();
    let path = folder.path();
    let dir = Path::new(&path);
    create_dir(dir.join(".strada")).unwrap();
    let before = runtime_entries_in(dir).unwrap();
    create_dir(dir.join(".strada-memory")).unwrap();
    write(dir.join(".strada-memory/model-intelligence.db"), "").unwrap();
    write(dir.join(".strada-memory/dynamic-profiles.db"), "").unwrap();
    create_dir(dir.join(".strada/locks")).unwrap();
    assert_eq!(
        new_runtime_entries(dir, &before).unwrap(),
        [
            ".strada-memory/dynamic-profiles.db",
            ".strada-memory/model-intelligence.db",
            ".strada/locks"
        ]
    );
    let now = runtime_entries_in(dir).unwrap();
    assert!(new_runtime_entries(dir, &now).unwrap().is_empty());
}
