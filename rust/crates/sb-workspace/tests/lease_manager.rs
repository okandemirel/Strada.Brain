//! `workspace-lease-manager.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease.rs"]
mod lease;

use common::native;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::*;
use lease::*;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLeaseKind;
use sb_rt::{Task, detach, race, set_timeout, sleep, start};
use sb_workspace::agents::multi::workspace_lease_manager::{
    WorkspaceCommandParams, WorkspaceCommandResult, WorkspaceCommandRunner,
    forget_salvaged_lease_roots,
};

/// Answers from a queue (then success with nothing) and keeps the calls.
fn scripted(
    answers: &[(i64, &str, &str)],
) -> (WorkspaceCommandRunner, Rc<RefCell<Vec<Vec<String>>>>) {
    let calls: Rc<RefCell<Vec<Vec<String>>>> = Rc::default();
    let queue = Rc::new(RefCell::new(
        answers
            .iter()
            .map(|(code, out, err)| (*code, (*out).to_owned(), (*err).to_owned()))
            .collect::<std::collections::VecDeque<_>>(),
    ));
    let seen = calls.clone();
    let runner: WorkspaceCommandRunner = Rc::new(move |params: WorkspaceCommandParams| {
        seen.borrow_mut().push(params.args);
        let (exit_code, stdout, stderr) = queue.borrow_mut().pop_front().unwrap_or_default();
        Box::pin(async move {
            Ok(WorkspaceCommandResult {
                stdout,
                stderr,
                exit_code,
                timed_out: false,
                duration_ms: 1.0,
            })
        })
    });
    (runner, calls)
}

struct Dirs {
    temp: TempDir,
}

impl Dirs {
    fn new() -> Self {
        Dirs {
            temp: TempDir::new().unwrap(),
        }
    }
    fn dir(&self, name: &str) -> String {
        let dir = native(self.temp.join(name));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}

fn with_runner(
    project: &str,
    lease_root: &str,
    runner: WorkspaceCommandRunner,
) -> WorkspaceLeaseManager {
    WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
        project_root: project.to_owned(),
        lease_root: Some(lease_root.to_owned()),
        command_runner: Some(runner),
        ..Default::default()
    })
    .unwrap()
}

#[test]
fn creates_a_git_worktree_lease_and_removes_it_on_release() {
    let dirs = Dirs::new();
    let (project, root) = (dirs.dir("project"), dirs.dir("leases"));
    put(&project, "README.md", "hello");
    let (runner, calls) = scripted(&[(0, "true", ""), (0, "", ""), (0, "", "")]);
    let manager = with_runner(&project, &root, runner);
    let (kind, path) = run(async move {
        let lease = manager
            .acquire_lease(WorkspaceLeaseRequest {
                label: Some("review worker".to_owned()),
                worker_id: Some("worker-a".to_owned()),
                ..Default::default()
            })
            .await
            .unwrap();
        let out = (lease.kind(), lease.path());
        lease.release().await.unwrap();
        lease.release().await.unwrap();
        out
    });
    assert_eq!(kind, WorkspaceLeaseKind::GitWorktree);
    assert!(path.contains(&root));
    assert!(path.contains("worker-a"));
    let calls = calls.borrow();
    assert_eq!(
        calls[0],
        ["-C", &project, "rev-parse", "--is-inside-work-tree"]
    );
    assert_eq!(calls[1][0], "-C");
    assert_eq!(calls[1][2], "worktree");
    assert!(calls[1].contains(&path));
    // Located rather than indexed: seeding a worktree also reads submodules and the project's
    // uncommitted state.
    let remove = calls
        .iter()
        .find(|args| args.iter().any(|a| a == "worktree") && args.iter().any(|a| a == "remove"))
        .unwrap();
    assert_eq!(
        *remove,
        ["-C", &project, "worktree", "remove", "--force", &path]
    );
}

#[test]
fn yields_to_the_event_loop_while_seeding_a_large_temp_copy() {
    let dirs = Dirs::new();
    let (project, root) = (dirs.dir("project"), dirs.dir("leases"));
    for d in 0..12 {
        for f in 0..40 {
            put(
                &project,
                &format!("dir-{d}/file-{f}.txt"),
                &format!("payload-{d}-{f}").repeat(64),
            );
        }
    }
    let (runner, _) = scripted(&[]);
    let manager = with_runner(&project, &root, runner);
    let (fired, text) = run(async move {
        let fired = Rc::new(Cell::new(false));
        let flag = fired.clone();
        let timer = set_timeout(0.0, move || flag.set(true));
        let lease = manager
            .acquire_lease(WorkspaceLeaseRequest {
                label: Some("big worker".to_owned()),
                force_temp_copy: true,
                ..Default::default()
            })
            .await
            .unwrap();
        timer.clear();
        let text = read(&lease.path(), "dir-5/file-7.txt");
        lease.release().await.unwrap();
        (fired.get(), text)
    });
    assert!(fired, "the event loop was blocked for the whole seed");
    assert_eq!(text, "payload-5-7".repeat(64));
}

#[test]
fn falls_back_to_a_temp_copy_when_git_worktree_setup_fails() {
    let dirs = Dirs::new();
    let (project, root) = (dirs.dir("project"), dirs.dir("leases"));
    put(&project, "src/file.txt", "payload");
    put(&project, ".git/config", "secret");
    let (runner, _) = scripted(&[(0, "true", ""), (1, "", "worktree unavailable")]);
    let manager = with_runner(&project, &root, runner);
    run(async move {
        let lease = manager
            .acquire_lease(WorkspaceLeaseRequest {
                label: Some("analysis worker".to_owned()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(lease.kind(), WorkspaceLeaseKind::TempCopy);
        assert!(exists(&lease.path(), "src/file.txt"));
        assert_eq!(read(&lease.path(), "src/file.txt"), "payload");
        assert!(!exists(&lease.path(), ".git"));
        lease.release().await.unwrap();
        lease.release().await.unwrap();
        assert!(!std::path::Path::new(&lease.path()).exists());
    });
}

#[test]
fn can_be_forced_to_use_a_temp_copy_without_consulting_git() {
    let dirs = Dirs::new();
    let (project, root) = (dirs.dir("project"), dirs.dir("leases"));
    put(&project, "notes.txt", "forced");
    let (runner, calls) = scripted(&[]);
    let manager = with_runner(&project, &root, runner);
    let seen = calls.clone();
    run(async move {
        let lease = manager
            .acquire_lease(WorkspaceLeaseRequest {
                force_temp_copy: true,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(lease.kind(), WorkspaceLeaseKind::TempCopy);
        assert_eq!(read(&lease.path(), "notes.txt"), "forced");
        assert_eq!(seen.borrow().len(), 0);
        lease.release().await.unwrap();
    });
}

#[test]
fn can_derive_a_temp_copy_lease_from_an_existing_workspace_root() {
    let dirs = Dirs::new();
    let (project, root) = (dirs.dir("project"), dirs.dir("leases"));
    let parent = common::native(format!("{root}/workspace-lease-derived-parent"));
    put(&project, "base.txt", "project");
    put(&parent, "base.txt", "parent");
    put(&parent, "child.txt", "derived");
    put(&parent, "dist/bundle.js", "compiled");
    put(
        &parent,
        "node_modules/left-pad/index.js",
        "module.exports = 0;",
    );
    let (runner, calls) = scripted(&[]);
    let manager = with_runner(&project, &root, runner);
    let seen = calls.clone();
    run(async move {
        let lease = manager
            .acquire_lease(WorkspaceLeaseRequest {
                worker_id: Some("worker-derived".to_owned()),
                source_root: Some(parent.clone()),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(lease.kind(), WorkspaceLeaseKind::TempCopy);
        assert_eq!(lease.source_root(), parent);
        assert_eq!(read(&lease.path(), "base.txt"), "parent");
        assert_eq!(read(&lease.path(), "child.txt"), "derived");
        assert_eq!(read(&lease.path(), "dist/bundle.js"), "compiled");
        assert!(!exists(&lease.path(), "node_modules"));
        assert_eq!(seen.borrow().len(), 0);
        lease.release().await.unwrap();
    });
}

#[test]
fn rejects_source_roots_outside_the_project_and_lease_roots() {
    let dirs = Dirs::new();
    let (project, root, unrelated) = (
        dirs.dir("project"),
        dirs.dir("leases"),
        dirs.dir("unrelated"),
    );
    put(&project, "base.txt", "project");
    put(&unrelated, "secret.txt", "outside");
    let manager = with_runner(&project, &root, scripted(&[]).0);
    let failed = run(async move {
        manager
            .acquire_lease(WorkspaceLeaseRequest {
                source_root: Some(unrelated),
                worker_id: Some("worker-outside".to_owned()),
                ..Default::default()
            })
            .await
            .err()
            .map(|e| e.to_string())
    });
    assert!(
        failed
            .unwrap()
            .contains("Workspace source root must be inside the project root or lease root")
    );
}

#[test]
fn a_lease_being_seeded_is_owned_from_the_first_byte_a_second_process_must_not_salvage_it() {
    let dirs = Dirs::new();
    let (project, root) = (dirs.dir("project"), dirs.dir("leases"));
    put(&project, "README.md", "hello");
    run(async move {
        // Process A: `worktree add` creates the folder, then blocks until released.
        let seeding: Task<()> = Task::pending();
        let seeded_path: Rc<RefCell<String>> = Rc::default();
        let (gate, seen) = (seeding.clone(), seeded_path.clone());
        let runner_a: WorkspaceCommandRunner = Rc::new(move |params: WorkspaceCommandParams| {
            let (gate, seen) = (gate.clone(), seen.clone());
            let has = |word: &str| params.args.iter().any(|a| a == word);
            let inside = has("rev-parse");
            let add = (!inside && has("worktree") && has("add"))
                .then(|| params.args[params.args.len() - 2].clone());
            if let Some(path) = &add {
                *seen.borrow_mut() = path.clone();
                put(path, "README.md", "hello");
            }
            Box::pin(async move {
                if add.is_some() {
                    gate.await;
                }
                Ok(WorkspaceCommandResult {
                    stdout: if inside {
                        "true".to_owned()
                    } else {
                        String::new()
                    },
                    duration_ms: 1.0,
                    ..Default::default()
                })
            })
        });
        let manager_a = with_runner(&project, &root, runner_a);
        let lease_task: Task<()> = Task::pending();
        let acquired: Rc<RefCell<Option<_>>> = Rc::default();
        let (done, slot) = (lease_task.clone(), acquired.clone());
        let acquiring = manager_a.acquire_lease(request("worker-a"));
        detach("acquire", async move {
            *slot.borrow_mut() = Some(acquiring.await.unwrap());
            done.settle(());
            Ok(())
        });
        for _ in 0..1000 {
            if !seeded_path.borrow().is_empty() {
                break;
            }
            sleep(5.0).await;
        }
        let seeded = seeded_path.borrow().clone();
        assert!(!seeded.is_empty());
        assert!(std::path::Path::new(&seeded).exists());

        // Process B: what a fresh process knows of salvaged roots, against the same lease root.
        let pruned: Task<()> = Task::pending();
        let signal = pruned.clone();
        let runner_b: WorkspaceCommandRunner = Rc::new(move |params: WorkspaceCommandParams| {
            if params.args.iter().any(|a| a == "prune") {
                signal.settle(());
            }
            Box::pin(async { Ok(WorkspaceCommandResult::default()) })
        });
        forget_salvaged_lease_roots();
        let _manager_b = with_runner(&project, &root, runner_b);
        // With nothing to salvage it never prunes, so the wait is bounded.
        race(vec![pruned.clone(), start(sleep(300.0))]).await;

        assert!(
            std::path::Path::new(&seeded).exists(),
            "process B salvaged and deleted A's live, half-seeded lease"
        );
        assert!(!exists(&project, ".strada/lease-conflicts"));

        seeding.settle(());
        lease_task.await;
        let lease = acquired.borrow_mut().take().unwrap();
        assert_eq!(lease.path(), seeded);
        assert!(exists(&lease.path(), ".strada-lease-owner.json"));
        // The pre-seed claim is retired once the in-dir sidecar exists.
        assert!(!std::path::Path::new(&format!("{}.claim.json", lease.path())).exists());
        lease.release().await.unwrap();
    });
}
