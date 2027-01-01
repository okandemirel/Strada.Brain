//! `workspace-uncommitted-state.test.ts`: the agent must see the project as the user sees it, not
//! as it was last committed. Real repositories.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease_b.rs"]
mod support;

use common::Slashed as _;
use std::cell::RefCell;
use std::rc::Rc;

use sb_workspace::agents::multi::workspace_change_review::default_runner;

use common::{TempDir, run};
use support::*;

const PLAYER: &str = "Assets/Player.cs";
const WIP: &str = "// the user's work in progress\n";

fn identify(repo: &str) {
    git(repo, &["config", "user.email", "t@t"]);
    git(repo, &["config", "user.name", "t"]);
    git(repo, &["config", "commit.gpgsign", "false"]);
}

fn commit_everything(root: &str, message: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
}

struct Project {
    dir: TempDir,
    leases: TempDir,
}

impl Project {
    /// A repository with one committed file, ready to be made dirty.
    fn new() -> Self {
        let project = Project {
            dir: TempDir::new().unwrap(),
            leases: TempDir::new().unwrap(),
        };
        let root = project.root();
        write(&root, PLAYER, "// committed\n");
        git(&root, &["init", "-q"]);
        identify(&root);
        commit_everything(&root, "initial");
        project
    }

    fn root(&self) -> String {
        self.dir.path()
    }

    async fn lease(&self) -> Rc<dyn WorkspaceLease> {
        let mut options = options(&self.root(), &self.leases.path());
        // `git add` of the two thousand files some cases make runs past the 30 seconds a git
        // command is given where the system's file writes are slow, as CI's Windows ones are.
        if cfg!(windows) {
            options.worktree_timeout_ms = Some(300_000.0);
        }
        // What git refused, for the assertion below to show.
        let refused = Rc::new(RefCell::new(Vec::new()));
        let (runner, seen) = (default_runner(), refused.clone());
        options.command_runner = Some(Rc::new(move |spec: WorkspaceCommandParams| {
            let command = spec.args.join(" ");
            let (running, seen) = (runner(spec), seen.clone());
            Box::pin(async move {
                let result = running.await;
                if let Ok(done) = &result
                    && done.exit_code != 0
                {
                    let last: Vec<&str> = done.stderr.lines().rev().take(4).collect();
                    seen.borrow_mut().push(format!(
                        "{command}: {} timed out: {} {last:?}",
                        done.exit_code, done.timed_out
                    ));
                }
                result
            })
        }));
        let asked = std::time::Instant::now();
        let lease = WorkspaceLeaseManager::new(options)
            .unwrap()
            .acquire_lease(WorkspaceLeaseRequest::default())
            .await
            .unwrap();
        assert_eq!(
            lease.kind(),
            WorkspaceLeaseKind::GitWorktree,
            "these assertions only mean anything on the worktree path (after {:?}; {:?})",
            asked.elapsed(),
            refused.borrow()
        );
        lease
    }
}

fn in_lease(lease: &Rc<dyn WorkspaceLease>, rel: &str) -> String {
    format!("{}/{rel}", lease.path())
}

#[test]
fn shows_an_uncommitted_edit_not_the_committed_version() {
    run(async {
        let project = Project::new();
        write(&project.root(), PLAYER, WIP);
        let lease = project.lease().await;
        assert_eq!(text(&in_lease(&lease, PLAYER)), WIP);
        lease.release().await.unwrap();
    });
}

#[test]
fn shows_a_file_the_user_created_but_never_committed() {
    run(async {
        // The setup-flow case: `git submodule add` writes .gitmodules and does not commit.
        let project = Project::new();
        write(
            &project.root(),
            ".gitmodules",
            "[submodule \"Strada.Core\"]\n",
        );
        write(&project.root(), "Assets/New/Lantern.cs", "// new\n");
        let lease = project.lease().await;
        assert!(there(&in_lease(&lease, ".gitmodules")));
        assert_eq!(text(&in_lease(&lease, "Assets/New/Lantern.cs")), "// new\n");
        lease.release().await.unwrap();
    });
}

#[test]
fn does_not_show_a_file_the_user_deleted() {
    run(async {
        let project = Project::new();
        rm(&format!("{}/{PLAYER}", project.root()));
        let lease = project.lease().await;
        assert!(!there(&in_lease(&lease, PLAYER)));
        lease.release().await.unwrap();
    });
}

#[test]
fn follows_a_rename_to_its_new_path() {
    run(async {
        let project = Project::new();
        git(&project.root(), &["mv", PLAYER, "Assets/Character.cs"]);
        let lease = project.lease().await;
        assert!(there(&in_lease(&lease, "Assets/Character.cs")));
        assert!(!there(&in_lease(&lease, PLAYER)));
        lease.release().await.unwrap();
    });
}

#[test]
fn ignores_files_git_is_ignoring() {
    run(async {
        // Unity projects carry a large ignored Library/.
        let project = Project::new();
        write(&project.root(), ".gitignore", "Library/\n");
        write(&project.root(), "Library/artifact.bin", "x".repeat(1000));
        let lease = project.lease().await;
        assert!(!there(&in_lease(&lease, "Library/artifact.bin")));
        lease.release().await.unwrap();
    });
}

#[test]
fn does_not_send_seeded_uncommitted_files_back_on_commit() {
    run(async {
        let project = Project::new();
        write(&project.root(), PLAYER, WIP);
        let lease = project.lease().await;
        write(&lease.path(), "Assets/Agent.cs", "// agent output\n");
        let result = lease.commit().await.unwrap().slashed();

        assert!(result.written.iter().any(|w| w == "Assets/Agent.cs"));
        assert!(!result.written.iter().any(|w| w == PLAYER));
        assert!(result.conflicts.is_empty());
        // And the user's in-progress edit survived untouched.
        assert_eq!(text(&format!("{}/{PLAYER}", project.root())), WIP);
        lease.release().await.unwrap();
    });
}

#[test]
fn asks_the_runner_not_to_truncate_the_listing() {
    run(async {
        // The default runner keeps the tail once output passes its cap, which is wrong for a
        // command whose output is the data.
        let project = Project::new();
        write(&project.root(), "Assets/New.cs", "// new\n");

        let seen: Rc<RefCell<Vec<WorkspaceCommandParams>>> = Rc::default();
        let record = seen.clone();
        let watching: WorkspaceCommandRunner = Rc::new(move |spec: WorkspaceCommandParams| {
            record.borrow_mut().push(spec.clone());
            spawn_sync(&WorkspaceCommandParams { env: None, ..spec })
        });
        let manager = manager_running(&project.root(), &project.leases.path(), watching);
        let lease = manager
            .acquire_lease(WorkspaceLeaseRequest::default())
            .await
            .unwrap();

        let status = seen
            .borrow()
            .iter()
            .find(|spec| has(&spec.args, "status"))
            .cloned()
            .expect("no git status call was made");
        assert!(
            status.max_output.unwrap() > 1_000_000.0,
            "the status listing was left to the default cap and can be silently cut"
        );
        lease.release().await.unwrap();
    });
}

#[test]
fn refuses_a_truncated_listing_rather_than_seeding_a_partial_workspace() {
    run(async {
        // A complete -z listing ends with a NUL.
        let project = Project::new();
        // The file exists, so a truncated listing naming it would be applied if the guard were off.
        write(&project.root(), "Assets/Partial.cs", "// partial\n");
        let truncating: WorkspaceCommandRunner = Rc::new(|spec: WorkspaceCommandParams| {
            if has(&spec.args, "status") {
                // The tail of a longer listing: no trailing NUL.
                return answer(0, "?? Assets/Partial.cs", "");
            }
            spawn_sync(&WorkspaceCommandParams { env: None, ..spec })
        });
        let manager = manager_running(&project.root(), &project.leases.path(), truncating);
        let lease = manager
            .acquire_lease(WorkspaceLeaseRequest::default())
            .await
            .unwrap();

        assert!(!there(&in_lease(&lease, "Assets/Partial.cs")));
        lease.release().await.unwrap();
    });
}

#[test]
fn seeds_every_uncommitted_assets_path_and_an_edit_to_the_last_commits_back() {
    run(async {
        let project = Project::new();
        for i in 0..2100 {
            write(
                &project.root(),
                &format!("Assets/Big/f{i}.txt"),
                format!("v{i}\n"),
            );
        }
        let lease = project.lease().await;
        let last = "Assets/Big/f2099.txt";
        assert!(there(&in_lease(&lease, last)));
        write(&lease.path(), last, "edited by the agent\n");
        let result = lease.commit().await.unwrap().slashed();
        assert!(!result.conflicts.iter().any(|c| c == last));
        assert_eq!(
            text(&format!("{}/{last}", project.root())),
            "edited by the agent\n"
        );
        lease.release().await.unwrap();
    });
}

#[test]
fn still_bounds_what_lies_outside_the_projects_content() {
    run(async {
        let project = Project::new();
        for i in 0..2100 {
            write(
                &project.root(),
                &format!("notes/n{i}.md"),
                format!("n{i}\n"),
            );
        }
        let lease = project.lease().await;
        // git lists paths in byte order; the count is what is bounded.
        let seeded = std::fs::read_dir(in_lease(&lease, "notes"))
            .unwrap()
            .count();
        assert_eq!(seeded, 2000);
        lease.release().await.unwrap();
    });
}

/// The real git, except that the named subcommand fails in the lease.
async fn lease_with_failing(project: &Project, subcommand: &'static str) -> Rc<dyn WorkspaceLease> {
    let root = project.root();
    let failing: WorkspaceCommandRunner = Rc::new(move |spec: WorkspaceCommandParams| {
        let in_lease =
            spec.args[1] != root && has(&spec.args, subcommand) && !has(&spec.args, "worktree");
        if in_lease {
            answer(1, "", &format!("fatal: could not {subcommand}"))
        } else {
            spawn_sync(&spec)
        }
    });
    manager_running(&project.root(), &project.leases.path(), failing)
        .acquire_lease(WorkspaceLeaseRequest::default())
        .await
        .unwrap()
}

#[test]
fn falls_back_to_a_copy_when_git_add_or_commit_fails_leaving_no_half_made_worktree() {
    for subcommand in ["add", "commit"] {
        run(async move {
            let project = Project::new();
            write(&project.root(), PLAYER, WIP);

            let lease = lease_with_failing(&project, subcommand).await;

            assert_eq!(lease.kind(), WorkspaceLeaseKind::TempCopy, "{subcommand}");
            assert!(!there(&in_lease(&lease, ".git")));
            assert_eq!(
                git(&project.root(), &["worktree", "list"]).lines().count(),
                1
            );
            assert_eq!(text(&in_lease(&lease, PLAYER)), WIP);
            lease.release().await.unwrap();
        });
    }
}

// A dirty submodule is a status entry with nothing to stage in the parent.
#[test]
fn keeps_the_worktree_when_the_uncommitted_state_leaves_nothing_to_stage() {
    run(async {
        let library = Project::new();
        let project = Project::new();
        let root = project.root();
        git(
            &root,
            &["submodule", "add", "-q", &library.root(), "Packages/Kit"],
        );
        commit_everything(&root, "kit");
        write(
            &root,
            "Packages/Kit/Assets/Player.cs",
            "// the user's work in the kit\n",
        );

        let lease = project.lease().await;
        lease.release().await.unwrap();
    });
}

// A worktree is the whole repository, so for a project below its top every repository-relative
// path lands one folder too deep.
#[test]
fn a_project_in_a_subdirectory_of_a_repository_is_leased_as_itself_and_publishes_back() {
    run(async {
        let (top, leases) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let root = top.join("game");
        write(&root, PLAYER, "// committed\n");
        git(&top.path(), &["init", "-q"]);
        identify(&top.path());
        commit_everything(&top.path(), "initial");
        write(&root, PLAYER, WIP);
        let manager = manager_over(&root, &leases.path());

        let lease = manager
            .acquire_lease(WorkspaceLeaseRequest::default())
            .await
            .unwrap();
        assert_eq!(text(&in_lease(&lease, PLAYER)), WIP);
        write(&lease.path(), "Assets/Enemy.cs", "// the agent's\n");
        let result = lease.commit().await.unwrap().slashed();

        assert_eq!(result.written, ["Assets/Enemy.cs"]);
        assert_eq!(text(&format!("{root}/Assets/Enemy.cs")), "// the agent's\n");
        assert!(!there(&format!("{root}/game")));
        assert_eq!(text(&format!("{root}/{PLAYER}")), WIP);
        lease.release().await.unwrap();
    });
}
