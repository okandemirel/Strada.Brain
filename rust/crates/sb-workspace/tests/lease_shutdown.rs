//! `workspace-shutdown-commit.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease.rs"]
mod lease;

use common::native;
use std::rc::Rc;

use common::*;
use lease::*;
use sb_contracts::AppError;
use sb_workspace::agents::multi::workspace_change_review::default_runner;
use sb_workspace::agents::multi::workspace_lease_manager::WorkspaceCommandRunner;

const WORK: &str = "Assets/Modules/WidgetShop/Tests/Runtime/DomainModelTests.cs";

fn repo() -> (TempDir, String, String) {
    let temp = TempDir::new().unwrap();
    let (root, leases) = (native(temp.join("project")), native(temp.join("leases")));
    init_repo(&root);
    put(&root, "Assets/Existing.cs", "// committed\n");
    commit_all(&root, "initial");
    (temp, root, leases)
}

#[test]
fn keeps_the_agent_s_work_when_leases_are_disposed() {
    let (_temp, root, leases) = repo();
    let manager = manager(&root, &leases);
    run(async move {
        let lease = manager.acquire_lease(Default::default()).await.unwrap();
        put(&lease.path(), WORK, "// the agent's work\n");
        manager.dispose().await;
        assert!(
            exists(&root, WORK),
            "the agent's file was discarded at shutdown"
        );
        assert_eq!(read(&root, WORK), "// the agent's work\n");
    });
}

#[test]
fn still_removes_the_workspace() {
    let (_temp, root, leases) = repo();
    let manager = manager(&root, &leases);
    run(async move {
        let lease = manager.acquire_lease(Default::default()).await.unwrap();
        put(&lease.path(), "Assets/New.cs", "// x\n");
        manager.dispose().await;
        assert!(!std::path::Path::new(&lease.path()).exists());
        assert_eq!(manager.active_lease_count(), 0);
    });
}

#[test]
fn keeps_the_workspace_when_the_commit_fails_codex_2026_09_12_q_11() {
    let (_temp, root, leases) = repo();
    // The commit throws where it asks the project's tree, as "disk full" would.
    let real = default_runner();
    let failing: WorkspaceCommandRunner = Rc::new(move |params| {
        if params.args.iter().any(|a| a == "HEAD^{tree}") {
            return Box::pin(async { Err(AppError::new("disk full")) });
        }
        real(params)
    });
    let manager = WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
        project_root: root,
        lease_root: Some(leases),
        command_runner: Some(failing),
        ..Default::default()
    })
    .unwrap();
    run(async move {
        let lease = manager.acquire_lease(Default::default()).await.unwrap();
        put(&lease.path(), "Assets/OnlyHere.cs", "// the agent's work\n");

        manager.dispose().await;

        assert!(std::path::Path::new(&lease.path()).exists());
        assert_eq!(
            read(&lease.path(), "Assets/OnlyHere.cs"),
            "// the agent's work\n"
        );
        assert_eq!(manager.active_lease_count(), 0);
    });
}

#[test]
fn does_not_touch_a_file_the_user_changed_during_the_run() {
    let (_temp, root, leases) = repo();
    let manager = manager(&root, &leases);
    run(async move {
        let lease = manager.acquire_lease(Default::default()).await.unwrap();
        put(&lease.path(), "Assets/Existing.cs", "// agent edit\n");
        sb_rt::sleep(10.0).await;
        put(&root, "Assets/Existing.cs", "// the user's own edit\n");
        manager.dispose().await;
        assert_eq!(
            read(&root, "Assets/Existing.cs"),
            "// the user's own edit\n"
        );
    });
}
