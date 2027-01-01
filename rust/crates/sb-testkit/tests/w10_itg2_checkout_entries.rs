//! `tests/clean-checkout.test.ts`, "runtime entries": what counts as the runtime's own in a
//! folder, and what of it is new.
#![allow(clippy::unwrap_used)]

use std::fs::{create_dir, create_dir_all, write};
use std::path::Path;

use sb_testkit::tests::helpers::checkout_runtime_entries::{
    leaked_entries_message, new_runtime_entries, runtime_entries_in,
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

/// The text `leakedEntriesMessage` of the original gives for these two paths.
#[test]
fn the_message_of_a_leak_is_the_original_s() {
    let leaked = ["/work/.strada", "/work/.strada-memory/probe.db"].map(str::to_owned);
    assert_eq!(
        leaked_entries_message(&leaked),
        "This test file left /work/.strada, /work/.strada-memory/probe.db in the checkout it runs from; .gitignore hides them from git status. A relative default (.strada-memory/…) resolves against the working directory, and a vault or lock built from the install root lands beside the source: give the test a path inside its own temp folder. Measured: runtime entries that appeared between this file's setup and its end. Not measured: an entry that was already there (delete it after the fix, or this check stays blind to it), and which file wrote it — files in other workers share this checkout, so if this one does not write it, run it alone to confirm. docs/contracts/clean-checkout.md"
    );
}
