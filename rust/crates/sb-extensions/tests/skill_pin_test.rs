//! `src/skills/skill-pin.test.ts`. No test starts the real git: the one on the sandbox's PATH is
//! a stand-in which keeps git's rules that these cases rest on (it looks for `.git` upwards from
//! `-C`, stops at `GIT_CEILING_DIRECTORIES`, and fetches from a path only where
//! `GIT_ALLOW_PROTOCOL` allows `file`).

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use common::Sandbox;
use sb_extensions::skills::skill_pin::{
    describe_pin_drift, pull_skill_checkout, read_current_git_sha, read_pin, record_pinned_commit,
    write_pin,
};
use sb_js::json;

/// `.git` is a folder holding `HEAD` (the commit) and, for a clone, `origin`.
const GIT: &str = r#"#!/bin/sh
[ "$1" = -C ] || exit 1
dir="$2"
while [ ! -d "$dir/.git" ]; do
  parent=$(dirname "$dir")
  if [ "$parent" = "$dir" ] || [ "$parent" = "${GIT_CEILING_DIRECTORIES-}" ]; then
    echo "fatal: not a git repository (or any of the parent directories): .git" >&2
    exit 128
  fi
  dir="$parent"
done
case "$3" in
  rev-parse) cat "$dir/.git/HEAD"; exit 0;;
  pull)
    if [ -f "$dir/.git/origin" ]; then
      case ":${GIT_ALLOW_PROTOCOL-file}:" in
        *:file:*) ;;
        *) echo "fatal: transport 'file' not allowed" >&2; exit 128;;
      esac
    fi
    echo "Already up to date."; exit 0;;
esac
exit 1
"#;

const SHA: &str = "0123456789012345678901234567890123456789";

fn sandbox() -> Sandbox {
    let s = Sandbox::new(&json::parse("[]").unwrap());
    std::fs::write(format!("{}/bin/git", s.t), GIT).unwrap();
    s
}

/// The folder each case works in.
fn dir(s: &Sandbox) -> String {
    let dir = format!("{}/pin", s.t);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn init(dir: &str) {
    std::fs::create_dir_all(format!("{dir}/.git")).unwrap();
    std::fs::write(format!("{dir}/.git/HEAD"), format!("{SHA}\n")).unwrap();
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

#[test]
fn is_clean_at_the_pinned_commit_and_unverifiable_once_git_is_removed() {
    let s = sandbox();
    let (world, dir) = (s.world.clone(), dir(&s));
    init(&dir);
    sb_rt::run(async move {
        let sha = record_pinned_commit(world.clone(), dir.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(sha, SHA);
        let drift = describe_pin_drift(world.clone(), dir.clone(), "my-skill".to_owned())
            .await
            .unwrap();
        assert_eq!(drift, None);

        std::fs::remove_dir_all(format!("{dir}/.git")).unwrap();
        let message = describe_pin_drift(world, dir, "my-skill".to_owned())
            .await
            .unwrap()
            .unwrap();
        assert!(message.contains("cannot be verified"), "{message}");
        assert!(message.contains(&sha.chars().take(9).collect::<String>()));
    })
    .unwrap();
}

#[test]
fn never_reads_or_pulls_an_enclosing_repository_for_a_skill_dir_without_git() {
    let s = sandbox();
    let (world, dir) = (s.world.clone(), dir(&s));
    init(&dir);
    let skill = format!("{dir}/skills/inner");
    std::fs::create_dir_all(&skill).unwrap();
    sb_rt::run(async move {
        assert_eq!(
            read_current_git_sha(world.clone(), skill.clone()).await,
            None
        );
        assert_eq!(
            record_pinned_commit(world.clone(), skill.clone())
                .await
                .unwrap(),
            None
        );
        let pulled = pull_skill_checkout(&world, &skill).await.unwrap();
        assert_ne!(pulled.exit_code, 0);
        let stderr = pulled.stderr.to_string_lossy().to_lowercase();
        assert!(stderr.contains("not a git repository"), "{stderr}");
    })
    .unwrap();
}

#[test]
fn updates_over_https_only_as_install_does() {
    let s = sandbox();
    let (world, dir) = (s.world.clone(), dir(&s));
    // A clone of a repository that is a path.
    let checkout = format!("{dir}/skill");
    init(&checkout);
    std::fs::write(
        format!("{checkout}/.git/origin"),
        format!("{dir}/origin.git"),
    )
    .unwrap();
    let pulled =
        sb_rt::run(async move { pull_skill_checkout(&world, &checkout).await.unwrap() }).unwrap();
    assert_ne!(pulled.exit_code, 0);
    let stderr = pulled.stderr.to_string_lossy();
    assert!(stderr.contains("transport 'file' not allowed"), "{stderr}");
}
