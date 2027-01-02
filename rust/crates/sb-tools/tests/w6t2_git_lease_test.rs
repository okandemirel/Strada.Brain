//! The cases of `git-tools.test.ts` and `workspace-lease-switched.test.ts` that run the git
//! tools inside a workspace lease.

#![allow(clippy::unwrap_used)]

#[path = "w6t2_git_support/real.rs"]
mod real;

use std::rc::Rc;

use real::*;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_replay::TempDir;
use sb_tools::agents::tools::git_tools::{GitBranchTool, GitCommitTool};
use sb_workspace::agents::multi::workspace_change_review::default_runner;
use sb_workspace::agents::multi::workspace_lease_manager::{
    WorkspaceCommandRunner, WorkspaceLeaseManager, WorkspaceLeaseManagerOptions,
};

fn run(test: impl Future<Output = ()> + 'static) {
    sb_rt::run(test).unwrap();
}

/// The lease's own git commands, as isolated as the rest.
fn isolated_runner() -> WorkspaceCommandRunner {
    let run = default_runner();
    Rc::new(move |mut command| {
        let env = command.env.get_or_insert_default();
        env.extend(ISOLATION.map(|(name, value)| (name.to_owned(), Some(value.to_owned()))));
        run(command)
    })
}

async fn lease_of(root: &str, leases: &TempDir) -> Rc<dyn WorkspaceLease> {
    let manager = WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
        project_root: root.to_owned(),
        lease_root: Some(leases.path()),
        command_runner: Some(isolated_runner()),
        ..WorkspaceLeaseManagerOptions::default()
    })
    .unwrap();
    let lease = manager.acquire_lease(Default::default()).await.unwrap();
    assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);
    lease
}

async fn commit_in(path: &str, message: &str, files: Option<&str>) -> Answer {
    let files = files.map_or_else(String::new, |f| format!(r#","files":["{f}"]"#));
    let json = format!(r#"{{"message":"{message}"{files}}}"#);
    execute(&GitCommitTool::with_host(isolated()), &json, context(path)).await
}

fn shown(path: &str) -> String {
    git_in(path, &["show", "--name-only", "--format=", "HEAD"])
}

fn status(path: &str) -> String {
    git_in(path, &["status", "--porcelain"])
}

/// A repository and a lease of it, which holds the manager's owner file, untracked.
fn in_lease<F: Future<Output = ()> + 'static>(
    test: impl FnOnce(Rc<dyn WorkspaceLease>) -> F + 'static,
) {
    let repo = Repo::new();
    let leases = TempDir::new().unwrap();
    run(async move {
        let lease = lease_of(&repo.root, &leases).await;
        assert!(status(&lease.path()).contains("?? .strada-lease-owner.json"));
        test(lease.clone()).await;
        lease.release().await.unwrap();
    });
}

#[test]
fn commits_dot_and_star_without_the_lease_s_own_bookkeeping() {
    in_lease(|lease| async move {
        let path = lease.path();
        for (name, files) in [("Player.cs", "."), ("Enemy.cs", "*")] {
            write(&path, name, "class C {}\n");
            let result = commit_in(&path, &format!("add {name}"), Some(files)).await;
            assert!(!result.content.to_lowercase().contains("sensitive"));
            assert_eq!(result.is_error, None, "{name}: {result:?}");
            assert_eq!(shown(&path), name);
        }
        assert_eq!(status(&path), "?? .strada-lease-owner.json");
    });
}

#[test]
fn commits_what_a_shell_git_add_a_staged_and_leaves_the_owner_file_out_of_it() {
    in_lease(|lease| async move {
        let path = lease.path();
        write(&path, "Player.cs", "class Player {}\n");
        git_in(&path, &["add", "-A"]);
        let result = commit_in(&path, "add player", None).await;
        assert!(!result.content.to_lowercase().contains("sensitive"));
        assert_eq!(result.is_error, None, "{result:?}");
        assert_eq!(shown(&path), "Player.cs");
        assert_eq!(status(&path), "?? .strada-lease-owner.json");
    });
}

fn ignoring(pattern: &'static str) {
    in_lease(move |lease| async move {
        let path = lease.path();
        write(&path, ".gitignore", pattern);
        git_in(&path, &["add", ".gitignore"]);
        git_in(&path, &["commit", "-q", "-m", "ignore the lease's files"]);
        for (name, files) in [
            ("Player.cs", "."),
            ("Enemy.cs", "*"),
            ("Boss.cs", "Boss.cs"),
        ] {
            write(&path, name, "class C {}\n");
            let result = commit_in(&path, &format!("add {name}"), Some(files)).await;
            assert!(!result.content.to_lowercase().contains("ignored"));
            assert_eq!(result.is_error, None, "{name}: {result:?}");
            assert_eq!(shown(&path), name);
        }
        assert_eq!(
            git_in(&path, &["status", "--porcelain", "--ignored"]),
            "!! .strada-lease-owner.json"
        );
    });
}

#[test]
fn commits_dot_star_and_a_top_level_file_when_the_project_ignores_the_lease_s_files() {
    ignoring(".strada-lease-*.json\n");
}

#[test]
fn commits_dot_star_and_a_top_level_file_when_the_project_ignores_everything_strada_leaves() {
    ignoring(".strada*\n");
}

#[test]
fn still_refuses_a_file_of_that_name_anywhere_but_the_lease_s_top_level() {
    in_lease(|lease| async move {
        let path = lease.path();
        write(&path, "Assets/.strada-lease-owner.json", "{}\n");
        let before = git_in(&path, &["rev-parse", "HEAD"]);
        let result = commit_in(&path, "wip", Some(".")).await;
        assert!(result.failed());
        assert!(result.content.contains("Assets/.strada-lease-owner.json"));
        assert_eq!(git_in(&path, &["rev-parse", "HEAD"]), before);
    });
}

// ─── workspace-lease-switched.test.ts ───

/// main holds two commits and `older` is the first of them.
struct Project {
    _dir: TempDir,
    leases: TempDir,
    root: String,
}

fn project() -> Project {
    let dir = TempDir::new().unwrap();
    let root = dir.join("project");
    std::fs::create_dir(&root).unwrap();
    git_in(&root, &["init", "-q", "-b", "main"]);
    git_in(&root, &["config", "user.name", "t"]);
    git_in(&root, &["config", "user.email", "t@t"]);
    git_in(&root, &["config", "commit.gpgsign", "false"]);
    write(&root, ".gitattributes", "* -text\n");
    for (body, message) in [("first\n", "first"), ("second\n", "second")] {
        write(&root, "Assets/Lantern.cs", body);
        git_in(&root, &["add", "-A"]);
        git_in(&root, &["commit", "-qm", message]);
        if message == "first" {
            git_in(&root, &["branch", "older"]);
        }
    }
    Project {
        _dir: dir,
        leases: TempDir::new().unwrap(),
        root,
    }
}

async fn checkout_older(path: &str) -> Answer {
    let json = r#"{"action":"checkout","name":"older"}"#;
    execute(&GitBranchTool::with_host(isolated()), json, context(path)).await
}

#[test]
fn git_branch_refuses_the_checkout_in_a_lease_before_any_file_moves() {
    let project = project();
    run(async move {
        let lease = lease_of(&project.root, &project.leases).await;
        let result = checkout_older(&lease.path()).await;
        assert!(result.failed());
        assert!(result.content.contains("git show"));
        assert_eq!(read(&lease.path(), "Assets/Lantern.cs"), "second\n");
        lease.release().await.unwrap();
    });
}

#[test]
fn git_branch_still_checks_out_in_the_project_itself() {
    let project = project();
    run(async move {
        let result = checkout_older(&project.root).await;
        assert!(!result.failed());
        assert_eq!(read(&project.root, "Assets/Lantern.cs"), "first\n");
    });
}
