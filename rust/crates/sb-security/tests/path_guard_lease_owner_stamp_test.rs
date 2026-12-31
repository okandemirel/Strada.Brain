//! `src/security/path-guard-lease-owner-stamp.test.ts`. The owner file's stat reports the
//! times a case sets.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod paths_common;

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use paths_common::*;
use sb_replay::TempDir;
use sb_security::security::path_guard::observers::{owner_reads, pin_owner_times};
use sb_security::security::path_guard::{
    PATH_GUARD_CACHE_MAX_ROOTS, lease_owner_root_of, path_guard_cache_sizes,
    redirect_real_checkout_path,
};

const OWNER: &str = ".strada-lease-owner.json";
// Two checkouts whose owner records are the same size.
const GAME_A: &str = "/Users/x/GameA";
const GAME_B: &str = "/Users/x/GameB";
const SECOND_NS: i128 = 1_000_000_000;

fn now_ns() -> i128 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    i128::try_from(since.as_nanos()).unwrap()
}

fn pin(mtime_and_ctime: i128) {
    pin_owner_times(Some((mtime_and_ctime, mtime_and_ctime)));
}

fn owners_held() -> usize {
    path_guard_cache_sizes().1
}

/// A lease folder, its path and its owner file's.
fn lease() -> (TempDir, String, String) {
    let lease = TempDir::new().unwrap();
    let (root, file) = (lease.path(), lease.join(OWNER));
    (lease, root, file)
}

#[test]
fn names_the_new_checkout_when_rewritten_at_the_same_size_inside_one_tick() {
    let (_dir, root, file) = lease();
    pin(now_ns());
    write(&file, &owner_record(GAME_A));
    assert_eq!(
        lease_owner_root_of(&root).as_deref(),
        Some(resolved(GAME_A).as_str())
    );
    write(&file, &owner_record(GAME_B));
    assert_eq!(
        lease_owner_root_of(&root).as_deref(),
        Some(resolved(GAME_B).as_str())
    );
    assert_eq!(
        redirect_real_checkout_path(&root, &format!("{GAME_B}/Assets/a.cs")).as_deref(),
        Some(native("Assets/a.cs").as_str())
    );
    assert_eq!(
        redirect_real_checkout_path(&root, &format!("{GAME_A}/Assets/a.cs")),
        None
    );
}

#[test]
fn reads_a_settled_owner_file_again_when_its_ctime_moved() {
    let (_dir, root, file) = lease();
    let old = now_ns() - 7200 * SECOND_NS;
    pin(old);
    write(&file, &owner_record(GAME_A));
    assert_eq!(
        lease_owner_root_of(&root).as_deref(),
        Some(resolved(GAME_A).as_str())
    );
    write(&file, &owner_record(GAME_B));
    pin_owner_times(Some((old, old + 3600 * SECOND_NS)));
    assert_eq!(
        lease_owner_root_of(&root).as_deref(),
        Some(resolved(GAME_B).as_str())
    );
}

#[test]
fn judges_a_copied_owner_file_by_its_ctime() {
    // Copied with its mtime preserved, then rewritten inside the same ctime tick.
    let (_dir, root, file) = lease();
    pin_owner_times(Some((now_ns() - 7200 * SECOND_NS, now_ns())));
    write(&file, &owner_record(GAME_A));
    assert_eq!(
        lease_owner_root_of(&root).as_deref(),
        Some(resolved(GAME_A).as_str())
    );
    write(&file, &owner_record(GAME_B));
    assert_eq!(
        lease_owner_root_of(&root).as_deref(),
        Some(resolved(GAME_B).as_str())
    );
}

#[test]
fn reads_a_settled_owner_file_again_when_its_size_changed() {
    let (_dir, root, file) = lease();
    pin(now_ns() - 7200 * SECOND_NS);
    write(&file, &owner_record(GAME_A));
    assert_eq!(
        lease_owner_root_of(&root).as_deref(),
        Some(resolved(GAME_A).as_str())
    );
    let longer = "/Users/x/GameA-next";
    write(&file, &owner_record(longer));
    assert_eq!(
        lease_owner_root_of(&root).as_deref(),
        Some(resolved(longer).as_str())
    );
}

#[test]
fn reads_a_settled_owner_file_again_when_another_file_replaced_it() {
    let (_dir, root, file) = lease();
    pin(now_ns() - 7200 * SECOND_NS);
    write(&file, &owner_record(GAME_A));
    assert_eq!(
        lease_owner_root_of(&root).as_deref(),
        Some(resolved(GAME_A).as_str())
    );
    let next = format!("{file}.tmp");
    write(&next, &owner_record(GAME_B));
    fs::rename(&next, &file).unwrap();
    assert_eq!(
        lease_owner_root_of(&root).as_deref(),
        Some(resolved(GAME_B).as_str())
    );
}

#[test]
fn still_serves_a_settled_unchanged_owner_file_from_memory() {
    let (_dir, root, file) = lease();
    pin(now_ns() - 3600 * SECOND_NS);
    write(&file, &owner_record(GAME_A));
    assert_eq!(
        lease_owner_root_of(&root).as_deref(),
        Some(resolved(GAME_A).as_str())
    );
    let reads = owner_reads();
    assert_eq!(
        lease_owner_root_of(&root).as_deref(),
        Some(resolved(GAME_A).as_str())
    );
    assert_eq!(
        redirect_real_checkout_path(&root, &format!("{GAME_A}/Assets/a.cs")).as_deref(),
        Some(native("Assets/a.cs").as_str())
    );
    assert_eq!(owner_reads(), reads);
}

#[test]
fn remembers_settled_owners_and_no_more_than_the_bound() {
    let (lease, _, _) = lease();
    pin(now_ns() - 3600 * SECOND_NS);
    for i in 0..PATH_GUARD_CACHE_MAX_ROOTS + 20 {
        let root = lease.join(&format!("task-{i:x}"));
        mkdirs(&root);
        write(&format!("{root}/{OWNER}"), &owner_record(GAME_A));
        assert_eq!(
            lease_owner_root_of(&root).as_deref(),
            Some(resolved(GAME_A).as_str())
        );
    }
    assert_eq!(owners_held(), PATH_GUARD_CACHE_MAX_ROOTS);
}
