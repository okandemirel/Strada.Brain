//! `lease-derived-safety.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease.rs"]
mod lease;

use common::Slashed as _;
use common::native;
use common::*;
use lease::*;

struct Dirs {
    _temp: TempDir,
    project: String,
    lease_root: String,
}

fn dirs() -> Dirs {
    let temp = TempDir::new().unwrap();
    let (project, lease_root) = (native(temp.join("project")), native(temp.join("leases")));
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&lease_root).unwrap();
    Dirs {
        _temp: temp,
        project,
        lease_root,
    }
}

fn derived(parent: &str) -> WorkspaceLeaseRequest {
    WorkspaceLeaseRequest {
        label: Some("node".to_owned()),
        worker_id: Some("n1".to_owned()),
        source_root: Some(parent.to_owned()),
        force_temp_copy: true,
    }
}

#[test]
fn a_lease_derived_from_another_lease_skips_the_configured_heavy_directories() {
    let d = dirs();
    let parent = format!("{}/parent-lease", d.lease_root);
    put(&parent, "Library/huge.bin", &"x".repeat(1024));
    put(&parent, "Assets/Compass.cs", "class Compass {}");
    let manager = WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
        project_root: d.project.clone(),
        lease_root: Some(d.lease_root.clone()),
        additional_excludes: Some(["Library", "Temp", "Logs"].map(str::to_owned).to_vec()),
        ..Default::default()
    })
    .unwrap();
    run(async move {
        let lease = manager.acquire_lease(derived(&parent)).await.unwrap();
        assert!(exists(&lease.path(), "Assets/Compass.cs"));
        assert!(!exists(&lease.path(), "Library"));
        lease.release().await.unwrap();
    });
}

#[test]
fn conflict_quarantine_lands_under_the_project_not_inside_the_parent_lease() {
    let d = dirs();
    let parent = format!("{}/parent-lease", d.lease_root);
    put(&parent, "shared.txt", "original");
    let manager = manager(&d.project, &d.lease_root);
    let project = d.project.clone();
    run(async move {
        let lease = manager.acquire_lease(derived(&parent)).await.unwrap();
        // Both sides diverge: the lease edits, the source moves underneath it.
        put(&lease.path(), "shared.txt", "agent version");
        sb_rt::sleep(20.0).await;
        put(&parent, "shared.txt", "someone else");

        let result = lease.commit().await.unwrap().slashed();
        assert!(result.conflicts.contains(&"shared.txt".to_owned()));
        // Survives the parent's deletion because it is under the project root.
        let under = result.conflicts_quarantined_under.unwrap();
        assert!(std::path::Path::new(&under).starts_with(&project));
        let kept = std::fs::read_dir(format!("{project}/.strada/lease-conflicts")).unwrap();
        assert!(kept.count() > 0);
        lease.release().await.unwrap();
    });
}

#[test]
fn a_lease_whose_parent_is_gone_refuses_to_commit_rather_than_re_create_it_and_shutdown_keeps_it() {
    let d = dirs();
    put(&d.project, "Sundial.cs", "sundial");
    let manager = WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
        project_root: d.project.clone(),
        lease_root: Some(d.lease_root.clone()),
        prefer_git_worktree: Some(false),
        ..Default::default()
    })
    .unwrap();
    run(async move {
        let parent = manager
            .acquire_lease(WorkspaceLeaseRequest {
                label: Some("task".to_owned()),
                ..Default::default()
            })
            .await
            .unwrap();
        let child = manager
            .acquire_lease(WorkspaceLeaseRequest {
                label: Some("delegate".to_owned()),
                source_root: Some(parent.path()),
                force_temp_copy: true,
                ..Default::default()
            })
            .await
            .unwrap();
        put(&child.path(), "New.cs", "the delegate's file");
        // The caller publishes and releases first — the normal end of a task.
        parent.commit().await.unwrap().slashed();
        parent.release().await.unwrap();

        let result = child.commit().await.unwrap().slashed();

        assert_eq!(result.written, Vec::<String>::new());
        assert!(result.failed.join("\n").contains("no longer exists"));
        let gone = |path: &str| !std::path::Path::new(path).exists();
        assert!(gone(&parent.path()), "the released parent was re-created");

        manager.dispose().await;
        assert!(gone(&parent.path()));
        assert_eq!(
            read(&child.path(), "New.cs"),
            "the delegate's file",
            "shutdown released the only copy"
        );
    });
}

#[test]
fn refuses_the_shared_default_lease_root_under_vitest() {
    let d = dirs();
    // A test on the default lease root once deleted a running campaign's live lease.
    let made = WorkspaceLeaseManager::new_in(
        WorkspaceLeaseManagerOptions {
            project_root: d.project.clone(),
            ..Default::default()
        },
        &|name| (name == "VITEST").then(|| "true".to_owned()),
    );
    assert!(
        made.err()
            .unwrap()
            .to_string()
            .contains("isolated leaseRoot")
    );
}
