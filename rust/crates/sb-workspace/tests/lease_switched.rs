//! `workspace-lease-switched.test.ts`: a worktree lease publishes only while it stands on the
//! history it was seeded on. Its two `git_branch` cases belong to the git tools.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/shop.rs"]
mod shop;
#[path = "common/lease_b.rs"]
mod support;

use common::Slashed as _;
use std::rc::Rc;

use shop::*;

const NOTE: &str = "Assets/Lantern.cs";
const SHELF: &str = "Packages/Kit/Shelf.cs";

fn put(root: &str, body: &str, message: &str) {
    write(root, NOTE, body);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
}

fn read(root: &str) -> String {
    text(&format!("{root}/{NOTE}"))
}

struct Project {
    dir: TempDir,
    leases: TempDir,
    root: String,
}

/// main holds two commits; `older` is the first of them and `ahead` one past main.
fn project() -> Project {
    let dir = TempDir::new().unwrap();
    let root = dir.join("project");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    write(&root, ".gitattributes", "* -text\n");
    put(&root, "first\n", "first");
    git(&root, &["branch", "older"]);
    put(&root, "second\n", "second");
    git(&root, &["switch", "-q", "-c", "ahead"]);
    put(&root, "third\n", "third");
    git(&root, &["switch", "-q", "main"]);
    let leases = TempDir::new().unwrap();
    Project { dir, leases, root }
}

impl Project {
    async fn lease(&self) -> Rc<dyn WorkspaceLease> {
        let manager = manager_over(&self.root, &self.leases.path());
        let lease = manager.acquire_lease(Default::default()).await.unwrap();
        assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);
        lease
    }
}

fn assert_switched(failed: &[String]) {
    assert_eq!(failed.len(), 1, "{failed:?}");
    let why = "switched to another branch or commit";
    assert!(failed[0].contains(why), "{failed:?}");
}

fn switched_to(target: &'static str, wip: Option<&str>) {
    let project = project();
    if let Some(wip) = wip {
        write(&project.root, NOTE, wip);
    }
    run(async move {
        let before = read(&project.root);
        let lease = project.lease().await;
        git(&lease.path(), &["switch", "-q", "--detach", target]);
        let result = lease.commit().await.unwrap().slashed();
        assert_eq!(read(&project.root), before);
        assert_eq!(result.written, Vec::<String>::new());
        assert_switched(&result.failed);
        lease.release().await.unwrap();
    });
}

#[test]
fn switched_to_an_older_branch_over_uncommitted_work() {
    switched_to("older", Some("the user's work in progress\n"));
}

#[test]
fn switched_to_a_branch_ahead_with_a_clean_project() {
    switched_to("ahead", None);
}

#[test]
fn switched_to_the_commit_before_the_one_it_started_from() {
    switched_to("HEAD~1", Some("the user's work in progress\n"));
}

#[test]
fn keeps_the_commits_made_before_the_switch_on_a_salvage_branch() {
    let project = project();
    run(async move {
        let lease = project.lease().await;
        put(&lease.path(), "the worker's lantern\n", "worker: lantern");
        let made = git(&lease.path(), &["rev-parse", "HEAD"]);
        git(&lease.path(), &["switch", "-q", "older"]);
        publish(&lease).await;
        let list = [
            "branch",
            "--list",
            "lease-salvage/*",
            "--format=%(objectname)",
        ];
        assert_eq!(git(&project.root, &list), made);
        assert_eq!(read(&project.root), "second\n");
    });
}

#[test]
fn refuses_work_committed_on_a_branch_made_from_an_older_one() {
    let project = project();
    run(async move {
        let lease = project.lease().await;
        git(&lease.path(), &["switch", "-q", "-c", "work", "older"]);
        write(&lease.path(), "Assets/Jar.cs", "a jar\n");
        git(&lease.path(), &["add", "-A"]);
        git(&lease.path(), &["commit", "-qm", "worker: jar"]);
        let result = lease.commit().await.unwrap().slashed();
        assert_eq!(result.written, Vec::<String>::new());
        assert_eq!(read(&project.root), "second\n");
        lease.release().await.unwrap();
    });
}

fn still_publishes_after(work: fn(&str)) {
    let project = project();
    run(async move {
        let lease = project.lease().await;
        work(&lease.path());
        let result = lease.commit().await.unwrap().slashed();
        assert_eq!(result.failed, Vec::<String>::new());
        assert_eq!(read(&project.root), "worker\n");
        lease.release().await.unwrap();
    });
}

#[test]
fn still_publishes_after_a_branch_of_its_own() {
    still_publishes_after(|at| {
        git(at, &["switch", "-q", "-c", "work"]);
        put(at, "worker\n", "worker: work");
    });
}

#[test]
fn still_publishes_after_an_amended_commit() {
    still_publishes_after(|at| {
        write(at, NOTE, "worker\n");
        git(at, &["commit", "-qa", "--amend", "--no-edit"]);
    });
}

#[test]
fn still_publishes_after_a_reset_and_a_stash_that_keep_it_where_it_was() {
    still_publishes_after(|at| {
        put(at, "scratch\n", "worker: scratch");
        git(at, &["reset", "-q", "--hard", "HEAD~1"]);
        write(at, NOTE, "aside\n");
        git(at, &["stash", "-q"]);
        write(at, NOTE, "worker\n");
    });
}

#[test]
fn still_publishes_after_a_look_at_another_branch_and_back() {
    still_publishes_after(|at| {
        let start = git(at, &["rev-parse", "HEAD"]);
        git(at, &["switch", "-q", "older"]);
        git(at, &["switch", "-q", "--detach", &start]);
        write(at, NOTE, "worker\n");
    });
}

/// A project whose submodule has a branch `older`, one commit behind the recorded one.
fn project_with_kit() -> Project {
    let project = project();
    let kit = project.dir.join("kit");
    std::fs::create_dir(&kit).unwrap();
    git(&kit, &["init", "-q", "-b", "main"]);
    write(&kit, ".gitattributes", "* -text\n");
    write(&kit, "Shelf.cs", "one shelf\n");
    git(&kit, &["add", "-A"]);
    git(&kit, &["commit", "-qm", "one"]);
    git(&kit, &["branch", "older"]);
    write(&kit, "Shelf.cs", "two shelves\n");
    git(&kit, &["commit", "-qam", "two"]);
    let root = &project.root;
    git(root, &["submodule", "add", "-q", &kit, "Packages/Kit"]);
    git(root, &["commit", "-qm", "kit"]);
    project
}

#[test]
fn a_submodule_switched_inside_a_lease_publishes_nothing() {
    let project = project_with_kit();
    run(async move {
        let lease = project.lease().await;
        let sub = format!("{}/Packages/Kit", lease.path());
        git(&sub, &["switch", "-q", "--detach", "origin/older"]);
        let result = lease.commit().await.unwrap().slashed();
        let shelf = text(&format!("{}/{SHELF}", project.root));
        assert_eq!(shelf, "two shelves\n");
        assert_switched(&result.failed);
        lease.release().await.unwrap();
    });
}

#[test]
fn a_submodule_still_publishes_a_commit_made_on_top_of_the_recorded_one() {
    let project = project_with_kit();
    run(async move {
        let lease = project.lease().await;
        let sub = format!("{}/Packages/Kit", lease.path());
        write(&sub, "Shelf.cs", "three shelves\n");
        git(&sub, &["commit", "-qam", "worker: three"]);
        let result = lease.commit().await.unwrap().slashed();
        assert_eq!(result.failed, Vec::<String>::new());
        let shelf = text(&format!("{}/{SHELF}", project.root));
        assert_eq!(shelf, "three shelves\n");
        lease.release().await.unwrap();
    });
}
