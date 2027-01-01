//! What the cases of `workspace-lease-commit.test.ts` share: a project with one script, a lease
//! root beside it, and the file system's refusals.

#![allow(dead_code, unused_imports, clippy::unwrap_used)]

use std::rc::Rc;

pub use super::common::{TempDir, run};
pub use super::support::*;
use sb_workspace::agents::multi::workspace_change_review::default_runner;
use sb_workspace::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_workspace::agents::multi::workspace_lease_manager::faults;

pub const EXISTING: &str = "Assets/Scripts/Existing.cs";

/// The numbers a refused call carries, which the product names as Node does.
#[cfg(unix)]
pub use libc::{EACCES, ENOSPC};
/// `WSAEACCES`: `EACCES` to Node, `PermissionDenied` to `std`.
#[cfg(windows)]
pub const EACCES: i32 = 10013;
/// `ERROR_DISK_FULL`.
#[cfg(windows)]
pub const ENOSPC: i32 = 112;

/// `git` as the worker, whose name the commits carry.
pub fn worker(cwd: &str, args: &[&str]) -> String {
    let mut all = vec!["-c", "user.email=w@x", "-c", "user.name=worker"];
    all.extend(args);
    git(cwd, &all)
}

pub fn worker_commit(cwd: &str, message: &str) {
    worker(cwd, &["add", "-A"]);
    worker(cwd, &["commit", "-q", "-m", message]);
}

pub fn chmod(file: &str, mode: u32) {
    sb_log::node_fs::set_mode(file, mode).unwrap();
}

/// `utimesSync(file, at, at)`, `at` in whole seconds.
pub fn stamp(file: &str, seconds: u64) {
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    let times = std::fs::FileTimes::new().set_accessed(at).set_modified(at);
    super::common::for_times(file).set_times(times).unwrap();
}

/// `target`, a file or a folder with all it holds, cannot be listed, read or copied from. A
/// stand-in rather than `chmod 000`, which stops nobody who runs the tests as root.
pub fn make_unreadable(target: &str) {
    let target = super::common::native(target);
    let below = super::common::native(format!("{target}/"));
    faults::refuse(Some(Rc::new(move |call, from, _| {
        let read = matches!(call, "open" | "copyfile" | "scandir");
        (read && (from == target || from.starts_with(&below))).then_some(EACCES)
    })));
}

pub fn refuse(refusal: impl Fn(&str, &str, &str) -> Option<i32> + 'static) {
    // The paths the predicates are written for have `/`.
    let slashed = |path: &str| path.replace(std::path::MAIN_SEPARATOR, "/");
    faults::refuse(Some(Rc::new(move |call, from, to| {
        refusal(call, &slashed(from), &slashed(to))
    })));
}

pub fn allow_all() {
    faults::refuse(None);
}

pub fn holds(list: &[String], item: &str) -> bool {
    list.iter().any(|entry| entry == item)
}

pub fn starts(list: &[String], start: &str) -> bool {
    list.iter().any(|entry| entry.starts_with(start))
}

pub fn quarantined(result: &WorkspaceCommitResult, rel: &str) -> String {
    let under = result.conflicts_quarantined_under.as_ref().unwrap();
    text(&format!("{under}/{rel}"))
}

pub fn replayed(result: &WorkspaceCommitResult) -> Option<f64> {
    result.commits_replayed.as_ref().map(|r| r.replayed)
}

/// Waits until nothing is at `file`, five seconds at most.
pub async fn until_gone(file: &str) {
    for _ in 0..1000 {
        if !there(file) {
            return;
        }
        sb_rt::sleep(5.0).await;
    }
    panic!("{file} is still there");
}

/// A runner whose `nth` git call that `at` picks fails; every such call when `nth` is 0.
pub fn failing(at: fn(&[String]) -> bool, nth: usize) -> WorkspaceCommandRunner {
    let seen = std::cell::Cell::new(0);
    let real = default_runner();
    Rc::new(move |spec: WorkspaceCommandParams| {
        if at(&spec.args) {
            seen.set(seen.get() + 1);
            if nth == 0 || seen.get() == nth {
                return answer(1, "", "simulated failure");
            }
        }
        real(spec)
    })
}

pub struct Shop {
    _source: TempDir,
    _lease_root: TempDir,
    pub source: String,
    pub lease_root: String,
}

impl Shop {
    pub fn new() -> Self {
        let (source_dir, lease_dir) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (source, lease_root) = (source_dir.path(), lease_dir.path());
        write(&source, EXISTING, "original");
        Shop {
            _source: source_dir,
            _lease_root: lease_dir,
            source,
            lease_root,
        }
    }

    pub fn with_repo() -> Self {
        let shop = Shop::new();
        shop.commit_all("init");
        shop
    }

    /// `git init` where there is none, and a commit of everything.
    pub fn commit_all(&self, message: &str) {
        git(&self.source, &["init", "-q"]);
        git(&self.source, &["add", "-A"]);
        git(&self.source, &["commit", "-qm", message]);
    }

    pub fn at(&self, rel: &str) -> String {
        super::common::native(format!("{}/{rel}", self.source))
    }

    pub fn read(&self, rel: &str) -> String {
        text(&self.at(rel))
    }

    pub fn put(&self, rel: &str, body: &str) {
        write(&self.source, rel, body);
    }

    pub fn git(&self, args: &[&str]) -> String {
        git(&self.source, args)
    }

    pub fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    pub fn plain_options(&self) -> WorkspaceLeaseManagerOptions {
        WorkspaceLeaseManagerOptions {
            prefer_git_worktree: Some(false),
            ..options(&self.source, &self.lease_root)
        }
    }

    pub fn manager(&self) -> WorkspaceLeaseManager {
        WorkspaceLeaseManager::new(self.plain_options()).unwrap()
    }

    /// The default lease kind on a git project: what a real task gets.
    pub fn git_manager(&self, runner: Option<WorkspaceCommandRunner>) -> WorkspaceLeaseManager {
        let excludes = ["Library", "Temp", "Logs", "Builds", "obj"];
        WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
            additional_excludes: Some(excludes.map(str::to_owned).to_vec()),
            command_runner: runner,
            ..options(&self.source, &self.lease_root)
        })
        .unwrap()
    }

    pub async fn copy(&self) -> Rc<dyn WorkspaceLease> {
        let request = temp_copy_request("t");
        self.manager().acquire_lease(request).await.unwrap()
    }

    pub async fn worktree(&self) -> Rc<dyn WorkspaceLease> {
        self.worktree_running(None).await
    }

    pub async fn worktree_running(
        &self,
        runner: Option<WorkspaceCommandRunner>,
    ) -> Rc<dyn WorkspaceLease> {
        let manager = self.git_manager(runner);
        manager.acquire_lease(request("t")).await.unwrap()
    }
}
