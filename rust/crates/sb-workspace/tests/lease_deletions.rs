//! `workspace-deletions.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease.rs"]
mod lease;

use common::Slashed as _;
use common::native;
use common::*;
use lease::*;

/// A project holding the given committed files, and a manager over it.
fn repo(files: &[(&str, &str)]) -> (TempDir, String, WorkspaceLeaseManager) {
    let temp = TempDir::new().unwrap();
    let (root, leases) = (native(temp.join("project")), native(temp.join("leases")));
    init_repo(&root);
    for (rel, content) in files {
        put(&root, rel, content);
    }
    commit_all(&root, "initial");
    let manager = manager(&root, &leases);
    (temp, root, manager)
}

#[test]
fn reports_them_without_removing_them() {
    let (_temp, root, leases) = repo(&[
        ("Assets/Broken.asmdef", "{ bad json"),
        ("Assets/Keep.cs", "// keep\n"),
    ]);
    run(async move {
        let lease = leases.acquire_lease(Default::default()).await.unwrap();
        std::fs::remove_file(format!("{}/Assets/Broken.asmdef", lease.path())).unwrap();
        let result = lease.commit().await.unwrap().slashed();
        assert!(result.removed.contains(&"Assets/Broken.asmdef".to_owned()));
        // Reported, not acted on.
        assert!(exists(&root, "Assets/Broken.asmdef"));
        assert!(exists(&root, "Assets/Keep.cs"));
        lease.release().await.unwrap();
    });
}

#[test]
fn says_nothing_when_the_agent_deleted_nothing() {
    let (_temp, _root, leases) = repo(&[("Assets/Keep.cs", "// keep\n")]);
    run(async move {
        let lease = leases.acquire_lease(Default::default()).await.unwrap();
        put(&lease.path(), "Assets/New.cs", "// new\n");
        let result = lease.commit().await.unwrap().slashed();
        assert_eq!(result.removed, Vec::<String>::new());
        assert!(result.written.contains(&"Assets/New.cs".to_owned()));
        lease.release().await.unwrap();
    });
}

#[test]
fn does_not_report_a_file_the_agent_replaced() {
    let (_temp, root, leases) = repo(&[("Assets/Route.cs", "// old\n")]);
    run(async move {
        let lease = leases.acquire_lease(Default::default()).await.unwrap();
        put(&lease.path(), "Assets/Route.cs", "// new\n");
        let result = lease.commit().await.unwrap().slashed();
        assert_eq!(result.removed, Vec::<String>::new());
        assert_eq!(read(&root, "Assets/Route.cs"), "// new\n");
        lease.release().await.unwrap();
    });
}

#[test]
fn does_not_report_a_file_the_user_had_already_removed_themselves() {
    let (_temp, root, leases) = repo(&[("Assets/Gone.cs", "// x\n")]);
    run(async move {
        let lease = leases.acquire_lease(Default::default()).await.unwrap();
        std::fs::remove_file(format!("{}/Assets/Gone.cs", lease.path())).unwrap();
        std::fs::remove_file(format!("{root}/Assets/Gone.cs")).unwrap();
        let result = lease.commit().await.unwrap().slashed();
        assert_eq!(result.removed, Vec::<String>::new());
        lease.release().await.unwrap();
    });
}
