//! `capture-retention.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use std::time::{Duration, SystemTime};

use common::*;
use sb_workspace::agents::multi::capture_retention::*;

fn capture(root: &str, name: &str, age_minutes: u64, frames: usize, marked: bool) {
    let dir = format!("{root}/Recordings/{name}");
    std::fs::create_dir_all(&dir).unwrap();
    if marked {
        put(&dir, CAPTURE_MARKER_FILE, "lease");
    }
    let when = SystemTime::now() - Duration::from_secs(age_minutes * 60);
    let times = std::fs::FileTimes::new()
        .set_accessed(when)
        .set_modified(when);
    let touch = |path: &str| {
        std::fs::File::open(path).unwrap().set_times(times).unwrap();
    };
    for i in 0..frames {
        let file = put(&dir, &format!("frame_{i}.png"), &"x".repeat(100));
        touch(&file);
    }
    touch(&dir);
}

#[test]
fn keeps_the_newest_entries_and_reports_what_it_removed() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    for i in 0..30 {
        capture(&root, &format!("old_{i:02}"), 60 * 24 + i, 3, true);
    }
    capture(&root, "this_run", 1, 3, true);
    capture(&root, "last_run", 30, 3, true);

    let result = prune_capture_entries(&root, 25).unwrap();

    assert_eq!(
        (result.removed, result.bytes, result.kept, result.unmarked),
        (7.0, 7.0 * 305.0, 25.0, 0.0)
    );
    assert!(exists(&root, "Recordings/this_run"));
    assert!(exists(&root, "Recordings/last_run"));
    assert!(!exists(&root, "Recordings/old_29"));
    assert!(exists(&root, "Recordings/old_00"));
}

#[test]
fn does_nothing_below_the_limit_and_without_a_recordings_directory() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let counts = |r: CaptureRetentionResult| (r.removed, r.bytes, r.kept, r.unmarked);
    let none = prune_capture_entries(&root, CAPTURE_ENTRIES_TO_KEEP).unwrap();
    assert_eq!(counts(none), (0.0, 0.0, 0.0, 0.0));
    capture(&root, "a", 5, 3, true);
    capture(&root, "b", 4, 3, true);
    let two = prune_capture_entries(&root, 25).unwrap();
    assert_eq!(counts(two), (0.0, 0.0, 2.0, 0.0));
}

#[test]
fn never_prunes_an_entry_without_the_lease_marker() {
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    for i in 0..30 {
        capture(&root, &format!("take_{i:02}"), 60 * 24 + i, 1, false);
    }
    for i in 0..27 {
        capture(&root, &format!("lease_{i:02}"), 60 + i, 3, true);
    }
    let result = prune_capture_entries(&root, 25).unwrap();
    assert_eq!(result.removed, 2.0);
    assert_eq!(result.unmarked, 30.0);
    for i in 0..30 {
        assert!(exists(&root, &format!("Recordings/take_{i:02}")));
    }
    mark_capture_entry(&root, "take_29");
    assert!(exists(
        &root,
        &format!("Recordings/take_29/{CAPTURE_MARKER_FILE}")
    ));
}
