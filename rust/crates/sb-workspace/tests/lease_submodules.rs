//! `workspace-submodules.test.ts`: a worktree workspace must contain the project's submodules.
//! A recording runner stands for git.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease_b.rs"]
mod support;

use std::cell::RefCell;
use std::rc::Rc;

use common::{TempDir, run};
use support::*;

type Calls = Rc<RefCell<Vec<(Vec<String>, String)>>>;

/// Records git invocations; reports success unless the call is one to fail.
fn recording_runner(fails_submodules: bool) -> (WorkspaceCommandRunner, Calls) {
    let calls = Calls::default();
    let seen = calls.clone();
    let runner: WorkspaceCommandRunner = Rc::new(move |spec: WorkspaceCommandParams| {
        seen.borrow_mut().push((spec.args.clone(), spec.cwd));
        let args = spec.args;
        if has(&args, "rev-parse") {
            return answer(0, "true", "");
        }
        if has(&args, "worktree") && has(&args, "add") {
            // A real `git worktree add` creates the directory; the fake must too.
            std::fs::create_dir_all(&args[args.len() - 2]).unwrap();
            return answer(0, "", "");
        }
        if fails_submodules && has(&args, "submodule") {
            return answer(1, "", "fatal: could not read from remote");
        }
        answer(0, "", "")
    });
    (runner, calls)
}

struct Game {
    _root: TempDir,
    _leases: TempDir,
    manager: WorkspaceLeaseManager,
    calls: Calls,
}

/// A project that git would report as a repository, with or without submodules.
fn game(with_submodules: bool, fails_submodules: bool) -> Game {
    let (root, leases) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    if with_submodules {
        write(
            &root.path(),
            ".gitmodules",
            "[submodule \"Packages/Submodules/Strada.Core\"]\n\tpath = Packages/Submodules/Strada.Core\n\turl = https://example.invalid/Strada.Core.git\n",
        );
    }
    let (runner, calls) = recording_runner(fails_submodules);
    let manager = manager_running(&root.path(), &leases.path(), runner);
    Game {
        _root: root,
        _leases: leases,
        manager,
        calls,
    }
}

async fn lease(game: &Game) -> Rc<dyn WorkspaceLease> {
    let request = WorkspaceLeaseRequest::default();
    game.manager.acquire_lease(request).await.unwrap()
}

fn submodule_update(args: &[String]) -> bool {
    has(args, "submodule") && has(args, "update")
}

#[test]
fn checks_out_submodules_into_the_new_worktree() {
    run(async {
        let game = game(true, false);
        let lease = lease(&game).await;
        assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);

        let (args, cwd) = game
            .calls
            .borrow()
            .iter()
            .find(|(args, _)| submodule_update(args))
            .cloned()
            .expect("no `git submodule update` ran");
        assert!(has(&args, "--init"));
        assert!(has(&args, "--recursive"));
        // Inside the workspace, not the project.
        assert_eq!(cwd, lease.path());
        assert!(has(&args, "-C") && has(&args, &lease.path()));

        lease.release().await.unwrap();
    });
}

#[test]
fn runs_the_checkout_after_the_worktree_exists_not_before() {
    run(async {
        let game = game(true, false);
        let lease = lease(&game).await;

        let calls = game.calls.borrow().clone();
        let add = calls
            .iter()
            .position(|(args, _)| has(args, "worktree") && has(args, "add"))
            .unwrap();
        let sub = calls
            .iter()
            .position(|(args, _)| has(args, "submodule"))
            .unwrap();
        assert!(sub > add);

        lease.release().await.unwrap();
    });
}

#[test]
fn skips_the_checkout_when_the_project_has_no_submodules() {
    run(async {
        let game = game(false, false);
        let lease = lease(&game).await;
        assert!(
            !game
                .calls
                .borrow()
                .iter()
                .any(|(args, _)| submodule_update(args))
        );
        lease.release().await.unwrap();
    });
}

#[test]
fn still_hands_over_a_usable_workspace_when_the_checkout_fails() {
    run(async {
        let game = game(true, true);
        let lease = lease(&game).await;
        assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);
        assert!(there(&lease.path()));
        lease.release().await.unwrap();
    });
}
