//! What a git that says too much means to the checkout's restore: a call of `execFileSync` past
//! its `maxBuffer` throws, on either stream, and the folder on disk decides.

#![cfg(unix)]
#![allow(clippy::unwrap_used)]

mod acc3_project;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;

use acc3_project::*;
use sb_acceptance::campaign::acceptance_checkout::*;

const NAME: &str = "a_git_that_floods_a_stream_leaves_it_to_the_folder_on_disk";
const PROJECT: &str = "SB_ACCEPTANCE_CHECKOUT_PROJECT";

/// In a process of its own, whose `PATH` finds the stand-in first.
fn restore_in(project: &str) {
    let source = stored_source("m1", &[(row(), good_rule_check())]);
    let project = project.to_owned();
    let tamper = sb_rt::run(async move {
        let stored = StoredAcceptance {
            sources: &[source],
            error: None,
        };
        restore_committed_acceptance(&project, "cmp_a", stored).await
    })
    .unwrap();
    assert!(!tamper.is_empty());
}

#[test]
fn a_git_that_floods_a_stream_leaves_it_to_the_folder_on_disk() {
    if let Ok(project) = std::env::var(PROJECT) {
        return restore_in(&project);
    }
    for stream in ["1", "2"] {
        let root = Project::new();
        root.put("Assets/StradaAcceptance/More.cs", "class More {}\n");
        root.put(
            "bin/git",
            &format!("#!/bin/sh\nhead -c 1100000 /dev/zero | tr '\\0' ' ' >&{stream}\n"),
        );
        let bin = format!("{}/bin", root.path);
        fs::set_permissions(format!("{bin}/git"), fs::Permissions::from_mode(0o755)).unwrap();
        let ran = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME])
            .env(PROJECT, &root.path)
            .env("PATH", format!("{bin}:{}", std::env::var("PATH").unwrap()))
            .output()
            .unwrap();
        assert!(ran.status.success(), "stream {stream}");
    }
}

const TIMED: &str = "a_git_past_its_time_is_asked_to_end";
const TIMED_PROJECT: &str = "SB_ACCEPTANCE_TIMED_PROJECT";

/// The timeout of `execFileSync` sends SIGTERM, which git may still act on.
#[test]
fn a_git_past_its_time_is_asked_to_end() {
    if let Ok(project) = std::env::var(TIMED_PROJECT) {
        return restore_in(&project);
    }
    let root = Project::new();
    root.put("Assets/StradaAcceptance/More.cs", "class More {}\n");
    root.put(
        "bin/git",
        "#!/bin/sh\ntrap ': > \"$0.ended\"; exit 1' TERM\nsleep 30 >/dev/null 2>&1 &\nwait\n",
    );
    let bin = format!("{}/bin", root.path);
    fs::set_permissions(format!("{bin}/git"), fs::Permissions::from_mode(0o755)).unwrap();
    let ran = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TIMED])
        .env(TIMED_PROJECT, &root.path)
        .env("PATH", format!("{bin}:{}", std::env::var("PATH").unwrap()))
        .output()
        .unwrap();
    assert!(ran.status.success());
    assert!(fs::exists(format!("{bin}/git.ended")).unwrap());
}
