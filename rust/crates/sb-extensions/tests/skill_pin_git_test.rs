//! The cases of `src/skills/skill-pin.test.ts` that rest on what git itself does, run on the
//! system's git in local repositories only, as the original runs them: where `.git` is looked for,
//! and which transports a pull may use. The words asserted are git's own.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::process::Command;

use common::Sandbox;
use sb_extensions::skills::skill_pin::{
    describe_pin_drift, pull_skill_checkout, read_current_git_sha, record_pinned_commit,
};
use sb_js::json;

/// A world with no stand-in for git, and a folder of its own.
fn sandbox() -> (Sandbox, String) {
    let s = Sandbox::new(&json::parse(r#"[["home",null],["repo",null]]"#).unwrap());
    std::fs::remove_file(format!("{}/bin/git", s.t)).unwrap();
    let dir = format!("{}/repo", s.t);
    (s, dir)
}

fn git(s: &Sandbox, args: &[&str]) {
    let done = Command::new("git")
        .args(args)
        .env("HOME", format!("{}/home", s.t))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(done.status.success(), "git {args:?}: {done:?}");
}

fn init_with_a_commit(s: &Sandbox, dir: &str) {
    git(s, &["-C", dir, "init", "-q"]);
    git(
        s,
        &[
            "-C",
            dir,
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    );
}

#[test]
fn is_clean_at_the_pinned_commit_and_unverifiable_once_git_is_removed() {
    let (s, dir) = sandbox();
    init_with_a_commit(&s, &dir);
    let world = s.world.clone();
    sb_rt::run(async move {
        let sha = record_pinned_commit(world.clone(), dir.clone())
            .await
            .unwrap()
            .unwrap();
        assert!(sha.chars().count() == 40 && sha.chars().all(|c| "0123456789abcdef".contains(c)));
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
    let (s, dir) = sandbox();
    init_with_a_commit(&s, &dir);
    let skill = format!("{dir}/skills/inner");
    std::fs::create_dir_all(&skill).unwrap();
    let world = s.world.clone();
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
    let (s, dir) = sandbox();
    let origin = format!("{dir}/origin.git");
    let checkout = format!("{dir}/skill");
    git(&s, &["init", "-q", "--bare", &origin]);
    git(&s, &["clone", "-q", &origin, &checkout]);
    let world = s.world.clone();
    let pulled =
        sb_rt::run(async move { pull_skill_checkout(&world, &checkout).await.unwrap() }).unwrap();
    assert_ne!(pulled.exit_code, 0);
    let stderr = pulled.stderr.to_string_lossy();
    assert!(stderr.contains("transport 'file' not allowed"), "{stderr}");
}
