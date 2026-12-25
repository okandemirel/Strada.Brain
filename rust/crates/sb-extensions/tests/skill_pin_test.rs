//! `src/skills/skill-pin.test.ts`; the cases that rest on what git does are in
//! `skill_pin_git_test.rs`. No case here needs more than the sandbox's stand-in.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use common::Sandbox;
use sb_extensions::skills::skill_pin::{
    describe_pin_drift, read_pin, record_pinned_commit, write_pin,
};
use sb_js::json;

fn sandbox() -> Sandbox {
    Sandbox::new(&json::parse("[]").unwrap())
}

/// The folder each case works in.
fn dir(s: &Sandbox) -> String {
    let dir = format!("{}/pin", s.t);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn round_trips_a_written_pin() {
    let s = sandbox();
    let dir = dir(&s);
    let pin = sb_rt::run(async move {
        write_pin(dir.clone(), "abc123def4567890".to_owned())
            .await
            .unwrap();
        read_pin(dir).await
    })
    .unwrap()
    .unwrap();
    assert_eq!(pin.pinned_sha, "abc123def4567890");
    assert!(
        pin.pinned_at_iso
            .as_str()
            .is_some_and(|at| !at.to_string_lossy().is_empty())
    );
}

#[test]
fn returns_null_pin_when_none_was_recorded() {
    let s = sandbox();
    let dir = dir(&s);
    assert_eq!(sb_rt::run(read_pin(dir)).unwrap(), None);
}

#[test]
fn record_pinned_commit_is_null_for_a_non_git_directory() {
    let s = sandbox();
    let (world, dir) = (s.world.clone(), dir(&s));
    sb_rt::run(async move {
        let recorded = record_pinned_commit(world, dir.clone()).await.unwrap();
        assert_eq!(recorded, None);
        assert_eq!(read_pin(dir).await, None);
    })
    .unwrap();
}

#[test]
fn reports_nothing_for_a_never_pinned_directory() {
    let s = sandbox();
    let (world, dir) = (s.world.clone(), dir(&s));
    let drift = sb_rt::run(describe_pin_drift(world, dir, "my-skill".to_owned()))
        .unwrap()
        .unwrap();
    assert_eq!(drift, None);
}

#[test]
fn says_the_pin_cannot_be_verified_when_a_pinned_dir_has_no_readable_git_head() {
    let s = sandbox();
    let (world, dir) = (s.world.clone(), dir(&s));
    let message = sb_rt::run(async move {
        write_pin(dir.clone(), "abc123def4567890".to_owned())
            .await
            .unwrap();
        describe_pin_drift(world, dir, "my-skill".to_owned()).await
    })
    .unwrap()
    .unwrap()
    .unwrap();
    assert!(message.contains("abc123def"), "{message}");
    assert!(message.contains("cannot be verified"));
    assert!(message.contains("my-skill"));
}
