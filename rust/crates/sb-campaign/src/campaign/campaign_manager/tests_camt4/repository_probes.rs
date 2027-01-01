//! `src/campaign/campaign-repository-probes.test.ts`: a project with no repository costs no git
//! process. The git commands asked are those of a recording `git` first on `PATH`; the case runs
//! again in a child process for that, so that no other test is touched. The third case is W9-CAM4's
//! (`part3.json`). Windows starts no script for `git`: there git's own `GIT_TRACE` writes a line
//! for each command it is asked.

use std::process::Command;

use sb_replay::TempDir;

use super::super::repo::RepoState;
use super::{CampaignManager, Rig, run_test, write};

const ASKED: &str = "CAMT4_GIT_ASKED";

/// Runs `name` of this file in a child with a recording git in front. `false`: this is the child.
fn in_a_child(name: &str, extra: &[(&str, &str)]) -> bool {
    if std::env::var_os(ASKED).is_some() {
        return false;
    }
    let dir = TempDir::new().unwrap();
    let recording = recording_git(&dir);
    let module = module_path!().split_once("::").unwrap().1;
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("{module}::{name}"), "--nocapture"])
        .envs(recording)
        .env(ASKED, dir.join("asked"))
        .envs(extra.iter().copied())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    true
}

/// The environment that makes each git command write a line into the file `ASKED` names.
#[cfg(unix)]
fn recording_git(dir: &TempDir) -> Vec<(&'static str, String)> {
    use std::os::unix::fs::PermissionsExt as _;
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("git"))
        .find(|p| p.is_file())
        .unwrap();
    let fake = dir.join("git");
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> \"${ASKED}\"\nexec '{}' \"$@\"\n",
        real.display()
    );
    write(&fake, &script);
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        dir.path(),
        std::env::var("PATH").unwrap_or_default()
    );
    vec![("PATH", path)]
}

#[cfg(windows)]
fn recording_git(dir: &TempDir) -> Vec<(&'static str, String)> {
    vec![("GIT_TRACE", dir.join("asked"))]
}

fn asked() -> usize {
    let counted = |line: &str| cfg!(unix) || line.contains("trace: built-in:");
    std::fs::read_to_string(std::env::var(ASKED).unwrap())
        .map(|t| t.lines().filter(|line| counted(line)).count())
        .unwrap_or_default()
}

fn project() -> Rig {
    let rig = Rig::new("project");
    write(rig.path("Game.cs"), "class Game {}");
    rig
}

/// The process's environment, as `sb_app` hands it on.
fn manager(rig: &Rig) -> std::rc::Rc<CampaignManager> {
    let mut options = rig.options();
    options
        .env
        .extend(std::env::vars().filter(|(k, _)| k.starts_with("GIT_")));
    CampaignManager::new(options)
}

#[test]
fn answers_every_probe_without_starting_git() {
    if in_a_child("answers_every_probe_without_starting_git", &[]) {
        return;
    }
    run_test(async {
        let rig = project();
        // The temporary directory has no .git above it; say so, or the test proves nothing.
        assert!(!sb_acceptance::campaign::project_repository::git_above(
            &rig.project
        ));
        let manager = manager(&rig);

        assert_eq!(manager.project_revision_async().await, "");
        assert_eq!(manager.project_repo_state_async().await, RepoState::None);
        assert_eq!(asked(), 0);
    });
}

#[test]
fn still_asks_git_when_git_dir_points_it_at_a_repository_elsewhere() {
    let elsewhere = TempDir::new().unwrap();
    let git_dir = elsewhere.join("elsewhere.git");
    if in_a_child(
        "still_asks_git_when_git_dir_points_it_at_a_repository_elsewhere",
        &[("GIT_DIR", &git_dir)],
    ) {
        return;
    }
    run_test(async {
        let rig = project();
        let env = |name: &str| std::env::var(name).ok();
        assert!(
            !sb_acceptance::campaign::project_repository::certainly_no_repository(
                &rig.project,
                env
            )
        );
        manager(&rig).project_revision_async().await;
        assert!(asked() > 0);
    });
}
