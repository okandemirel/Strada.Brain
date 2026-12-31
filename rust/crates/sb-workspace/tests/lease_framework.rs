//! `workspace-lease-framework-packages.test.ts`: a lease never publishes a write into a Strada
//! framework package.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease.rs"]
mod lease;

use common::Slashed as _;
use common::native;
use common::*;
use lease::*;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLeaseKind;

const CORE_FILE: &str = "Packages/Submodules/Strada.Core/Runtime/Service.cs";
const CORE_NOTE: &str = "Packages/Submodules/Strada.Core/docs/retro.md";
const ORIGINAL: &str = "namespace Fw { public class Service {} }\n";
const PATCHED: &str = "namespace Fw { public class Service { /* patched */ } }\n";
const ROUTE: &str = "Assets/Scripts/Route.cs";

fn world() -> (TempDir, String, String) {
    let temp = TempDir::new().unwrap();
    let (source, leases) = (native(temp.join("source")), native(temp.join("leases")));
    put(&source, CORE_FILE, ORIGINAL);
    put(&source, "Assets/Scripts/Existing.cs", "original");
    (temp, source, leases)
}

fn labelled() -> WorkspaceLeaseRequest {
    WorkspaceLeaseRequest {
        label: Some("t".to_owned()),
        ..Default::default()
    }
}

#[test]
fn an_edited_framework_file_and_a_note_dropped_into_the_package_are_not_published_are_reported_and_are_kept_for_review()
 {
    let (_temp, source, leases) = world();
    let manager = WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
        project_root: source.clone(),
        lease_root: Some(leases),
        prefer_git_worktree: Some(false),
        ..Default::default()
    })
    .unwrap();
    run(async move {
        let lease = manager
            .acquire_lease(WorkspaceLeaseRequest {
                force_temp_copy: true,
                ..labelled()
            })
            .await
            .unwrap();
        // Seeded: the worker reads the framework it builds on.
        assert_eq!(read(&lease.path(), CORE_FILE), ORIGINAL);
        put(&lease.path(), CORE_FILE, PATCHED);
        put(&lease.path(), CORE_NOTE, "# what this run did");
        put(&lease.path(), ROUTE, "route");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(read(&source, CORE_FILE), ORIGINAL);
        assert!(!exists(&source, CORE_NOTE));
        assert_eq!(result.written, [ROUTE]);
        let mut refused = result.refused_framework_package.unwrap_or_default();
        refused.sort();
        let mut expected = vec![CORE_FILE.to_owned(), CORE_NOTE.to_owned()];
        expected.sort();
        assert_eq!(refused, expected);
        for path in [CORE_FILE, CORE_NOTE] {
            assert!(result.conflicts.iter().any(|c| c == path));
        }
        let kept = result.conflicts_quarantined_under.unwrap();
        assert_eq!(read(&kept, CORE_NOTE), "# what this run did");
    });
}

/// The framework vendored as plain files, a lease of the default kind, and its patch committed.
fn patched_project() -> (TempDir, String, WorkspaceLeaseManager) {
    let (temp, source, leases) = world();
    init_repo(&source);
    commit_all(&source, "vendor the framework as plain files");
    let manager = manager(&source, &leases);
    (temp, source, manager)
}

#[test]
fn a_committed_framework_edit_is_not_replayed_the_rest_of_the_commit_is() {
    let (_temp, source, manager) = patched_project();
    run(async move {
        let lease = manager.acquire_lease(labelled()).await.unwrap();
        assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);
        put(&lease.path(), CORE_FILE, PATCHED);
        put(&lease.path(), ROUTE, "route");
        commit_all(&lease.path(), "feat: route, and patch the framework");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(read(&source, CORE_FILE), ORIGINAL);
        assert_eq!(
            result.refused_framework_package,
            Some(vec![CORE_FILE.to_owned()])
        );
        assert_eq!(result.written, [ROUTE]);
        assert_eq!(result.commits_replayed.map(|c| c.replayed), Some(1.0));
        assert_eq!(
            git(&source, &["show", "--name-only", "--format=", "HEAD"]).trim(),
            ROUTE
        );
        assert_eq!(
            git(&source, &["show", &format!("HEAD:{CORE_FILE}")]).trim(),
            ORIGINAL.trim()
        );
    });
}

#[test]
fn a_framework_edit_committed_and_then_taken_back_never_enters_the_project_s_history() {
    let (_temp, source, manager) = patched_project();
    run(async move {
        let lease = manager.acquire_lease(labelled()).await.unwrap();
        put(&lease.path(), CORE_FILE, PATCHED);
        put(&lease.path(), ROUTE, "route");
        commit_all(&lease.path(), "feat: route, and patch the framework");
        put(&lease.path(), CORE_FILE, ORIGINAL);
        commit_all(&lease.path(), "chore: undo the framework patch");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(result.written, [ROUTE]);
        assert_eq!(
            git(
                &source,
                &[
                    "log",
                    "--format=%s",
                    "--",
                    "Packages/Submodules/Strada.Core"
                ]
            )
            .trim(),
            "vendor the framework as plain files"
        );
    });
}
