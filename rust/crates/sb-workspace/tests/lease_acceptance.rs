//! `workspace-lease-acceptance.test.ts`: a lease never writes or deletes the campaign's
//! acceptance checks.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease.rs"]
mod lease;

use common::Slashed as _;
use common::native;
use common::*;
use lease::*;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLeaseKind;

const CHECK: &str = "Assets/StradaAcceptance/M1/Acceptance_M1.cs";
const CHECK_META: &str = "Assets/StradaAcceptance/M1/Acceptance_M1.cs.meta";
const FOLDER_META: &str = "Assets/StradaAcceptance.meta";
const ROUTE: &str = "Assets/Scripts/Route.cs";
const CANONICAL: &str =
    "// REQ r1 — the jump is 2 units\nAssert.That(observed, Is.InRange(1.9, 2.1));\n";

struct World {
    _temp: TempDir,
    source: String,
    lease_root: String,
}

fn world() -> World {
    let temp = TempDir::new().unwrap();
    let (source, lease_root) = (native(temp.join("source")), native(temp.join("leases")));
    std::fs::create_dir_all(&lease_root).unwrap();
    put(&source, "Assets/Scripts/Existing.cs", "original");
    World {
        _temp: temp,
        source,
        lease_root,
    }
}

impl World {
    /// The campaign's checks for M1, committed the way the campaign commits them.
    fn with_checks(&self, committed: bool) {
        put(&self.source, CHECK, CANONICAL);
        put(
            &self.source,
            CHECK_META,
            "guid: 0123456789abcdef0123456789abcdef\n",
        );
        put(
            &self.source,
            FOLDER_META,
            "guid: fedcba9876543210fedcba9876543210\n",
        );
        if committed {
            init_repo(&self.source);
            commit_all(
                &self.source,
                "campaign: acceptance checks for M1 (system-owned)",
            );
        }
    }

    fn temp_copy(&self, project: &str) -> WorkspaceLeaseManager {
        WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
            project_root: project.to_owned(),
            lease_root: Some(self.lease_root.clone()),
            prefer_git_worktree: Some(false),
            ..Default::default()
        })
        .unwrap()
    }

    /// The default lease kind on a git project.
    fn git_lease(&self, project: &str) -> WorkspaceLeaseManager {
        manager(project, &self.lease_root)
    }
}

fn forced() -> WorkspaceLeaseRequest {
    WorkspaceLeaseRequest {
        label: Some("t".to_owned()),
        force_temp_copy: true,
        ..Default::default()
    }
}

fn labelled() -> WorkspaceLeaseRequest {
    WorkspaceLeaseRequest {
        label: Some("t".to_owned()),
        ..Default::default()
    }
}

fn show(dir: &str, args: &[&str]) -> String {
    git(dir, args).trim().to_owned()
}

fn sorted(mut list: Vec<String>) -> Vec<String> {
    list.sort();
    list
}

fn names(dir: &str) -> Vec<String> {
    sorted(
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect(),
    )
}

#[test]
fn a_new_check_the_worker_wrote_is_not_published_is_reported_and_its_bytes_are_kept_for_review() {
    let w = world();
    w.with_checks(false);
    let manager = w.temp_copy(&w.source);
    run(async move {
        let lease = manager.acquire_lease(forced()).await.unwrap();
        // Seeded: the worker can read the checks it is judged by.
        assert_eq!(read(&lease.path(), CHECK), CANONICAL);
        let planted = "Assets/StradaAcceptance/M1/Planted.cs".to_owned();
        put(&lease.path(), &planted, "Assert.Pass();");
        put(&lease.path(), ROUTE, "route");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert!(!exists(&w.source, &planted));
        assert_eq!(result.conflicts, std::slice::from_ref(&planted));
        assert_eq!(result.refused_system_owned, Some(vec![planted.clone()]));
        assert_eq!(result.written, [ROUTE]);
        let kept = result.conflicts_quarantined_under.unwrap();
        assert_eq!(read(&kept, &planted), "Assert.Pass();");
    });
}

#[test]
fn an_edited_check_is_not_published_and_its_commit_is_not_replayed_the_rest_of_the_commit_is() {
    let w = world();
    w.with_checks(true);
    let manager = w.git_lease(&w.source);
    run(async move {
        let lease = manager.acquire_lease(labelled()).await.unwrap();
        assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);
        put(&lease.path(), CHECK, "Assert.Pass();");
        put(
            &lease.path(),
            FOLDER_META,
            "guid: 00000000000000000000000000000000\n",
        );
        put(&lease.path(), ROUTE, "route");
        commit_all(&lease.path(), "feat: route, and make the jump check pass");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(read(&w.source, CHECK), CANONICAL);
        assert!(read(&w.source, FOLDER_META).contains("fedcba98"));
        assert_eq!(
            sorted(result.refused_system_owned.unwrap_or_default()),
            sorted(vec![CHECK.to_owned(), FOLDER_META.to_owned()])
        );
        for path in [CHECK, FOLDER_META] {
            assert!(result.conflicts.iter().any(|c| c == path));
        }
        assert_eq!(result.written, [ROUTE]);
        // The replayed commit carries the worker's code and nothing of the checks.
        assert_eq!(result.commits_replayed.map(|c| c.replayed), Some(1.0));
        assert_eq!(
            show(&w.source, &["show", "--name-only", "--format=", "HEAD"]),
            ROUTE
        );
        assert_eq!(
            show(&w.source, &["show", &format!("HEAD:{CHECK}")]),
            CANONICAL.trim()
        );
        assert_eq!(
            show(
                &w.source,
                &["log", "--format=%s", "--", "Assets/StradaAcceptance"]
            ),
            "campaign: acceptance checks for M1 (system-owned)"
        );
    });
}

#[test]
fn an_edit_the_worker_committed_and_then_took_back_never_enters_the_project_s_history() {
    let w = world();
    w.with_checks(true);
    let manager = w.git_lease(&w.source);
    run(async move {
        let lease = manager.acquire_lease(labelled()).await.unwrap();
        put(&lease.path(), CHECK, "Assert.Pass();");
        put(&lease.path(), ROUTE, "route");
        commit_all(&lease.path(), "feat: route, and make the jump check pass");
        put(&lease.path(), CHECK, CANONICAL);
        commit_all(&lease.path(), "chore: put the check back");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(read(&w.source, CHECK), CANONICAL);
        // Nothing differed from the project, so nothing was refused.
        assert_eq!(
            result.refused_system_owned.unwrap_or_default(),
            Vec::<String>::new()
        );
        assert_eq!(result.conflicts, Vec::<String>::new());
        assert_eq!(
            show(
                &w.source,
                &["log", "--format=%s", "--", "Assets/StradaAcceptance"]
            ),
            "campaign: acceptance checks for M1 (system-owned)"
        );
        assert_eq!(
            show(&w.source, &["show", &format!("HEAD:{ROUTE}")]),
            "route"
        );
    });
}

#[test]
fn holds_when_the_project_is_reached_through_a_symlink_and_a_link_in_it_leads_into_the_folder() {
    let w = world();
    w.with_checks(false);
    // The project by a second name.
    let second = format!("{}-link", w.source);
    link(&w.source, &second);
    // A link INSIDE the project that leads into the folder.
    link(
        &format!("{}/Assets/StradaAcceptance", w.source),
        &format!("{}/Assets/Scripts/Checks", w.source),
    );
    let manager = w.temp_copy(&second);
    run(async move {
        let lease = manager.acquire_lease(forced()).await.unwrap();
        let planted = "Assets/StradaAcceptance/M2/Planted.cs".to_owned();
        put(&lease.path(), &planted, "Assert.Pass();");
        // The worker replaces the project's link with a real directory in its lease.
        let through = "Assets/Scripts/Checks/M1/Through.cs".to_owned();
        let checks = format!("{}/Assets/Scripts/Checks", lease.path());
        match std::fs::symlink_metadata(&checks) {
            Ok(found) if found.is_dir() => std::fs::remove_dir_all(&checks).unwrap(),
            // `unlink`, which takes a link to a folder away on Windows too.
            Ok(_) => sb_log::node_fs::remove_file(&checks).unwrap(),
            Err(_) => {}
        }
        put(&lease.path(), &through, "Assert.Pass();");
        put(&lease.path(), ROUTE, "route");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(
            sorted(result.refused_system_owned.unwrap_or_default()),
            sorted(vec![planted.clone(), through])
        );
        assert_eq!(result.written, [ROUTE]);
        assert!(!exists(&w.source, &planted));
        assert!(!exists(&w.source, "Assets/StradaAcceptance/M1/Through.cs"));
        assert_eq!(
            names(&format!("{}/Assets/StradaAcceptance/M1", w.source)),
            ["Acceptance_M1.cs", "Acceptance_M1.cs.meta"]
        );
    });
}

#[test]
fn holds_on_a_git_worktree_lease_of_a_project_reached_through_a_symlink() {
    let w = world();
    w.with_checks(true);
    let second = format!("{}-link", w.source);
    link(&w.source, &second);
    let manager = w.git_lease(&second);
    run(async move {
        let lease = manager.acquire_lease(labelled()).await.unwrap();
        assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);
        let planted = "Assets/StradaAcceptance/M1/Planted.cs".to_owned();
        put(&lease.path(), &planted, "Assert.Pass();");
        put(&lease.path(), CHECK, "Assert.Pass();");
        put(&lease.path(), ROUTE, "route");
        commit_all(&lease.path(), "feat: route, and make the jump check pass");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(
            sorted(result.refused_system_owned.unwrap_or_default()),
            sorted(vec![CHECK.to_owned(), planted.clone()])
        );
        assert_eq!(result.written, [ROUTE]);
        assert!(!exists(&w.source, &planted));
        assert_eq!(read(&w.source, CHECK), CANONICAL);
        assert_eq!(
            show(&w.source, &["show", "--name-only", "--format=", "HEAD"]),
            ROUTE
        );
    });
}

#[test]
fn holds_however_the_folder_s_name_is_cased_before_the_campaign_has_created_it() {
    let w = world();
    let manager = w.temp_copy(&w.source);
    run(async move {
        let lease = manager.acquire_lease(forced()).await.unwrap();
        let planted = "Assets/stradaACCEPTANCE/M1/Acceptance_M1.cs".to_owned();
        put(&lease.path(), &planted, "Assert.Pass();");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(result.refused_system_owned, Some(vec![planted]));
        assert_eq!(result.written, Vec::<String>::new());
        assert_eq!(names(&format!("{}/Assets", w.source)), ["Scripts"]);
    });
}

#[test]
fn an_untouched_seeded_check_is_neither_a_conflict_nor_a_refusal() {
    let w = world();
    w.with_checks(true);
    let manager = w.git_lease(&w.source);
    run(async move {
        let lease = manager.acquire_lease(labelled()).await.unwrap();
        put(&lease.path(), ROUTE, "route");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(result.conflicts, Vec::<String>::new());
        assert_eq!(result.refused_system_owned, None);
        assert_eq!(result.written, [ROUTE]);
    });
}

#[test]
fn a_deleted_check_stays_in_the_project_even_where_every_commit_that_touched_it_was_the_campaign_s()
{
    let w = world();
    w.with_checks(true);
    // Positive control: the same history rule DOES apply to a campaign leftover.
    put(&w.source, "Assets/Scripts/Leftover.cs", "leftover");
    commit_all(&w.source, "campaign: Sprint 1 — project setup");
    // A project from before the lease ledger: the history rule decides.
    assert!(!exists(&w.source, ".strada/lease-written.log"));
    let manager = w.git_lease(&w.source);
    run(async move {
        let lease = manager.acquire_lease(labelled()).await.unwrap();
        for rel in [CHECK, CHECK_META, FOLDER_META, "Assets/Scripts/Leftover.cs"] {
            std::fs::remove_file(format!("{}/{rel}", lease.path())).unwrap();
        }
        commit_all(&lease.path(), "chore: remove the checks that fail");

        let result = lease.commit().await.unwrap().slashed();
        lease.release().await.unwrap();

        assert_eq!(read(&w.source, CHECK), CANONICAL);
        assert!(exists(&w.source, CHECK_META));
        assert!(exists(&w.source, FOLDER_META));
        for path in [CHECK, CHECK_META, FOLDER_META] {
            assert!(result.removed.iter().any(|r| r == path));
        }
        let deleted: Vec<&str> = result
            .deleted
            .iter()
            .map(|d| d.split(" — ").next().unwrap_or_default())
            .collect();
        assert_eq!(deleted, ["Assets/Scripts/Leftover.cs"]);
        assert!(!exists(&w.source, "Assets/Scripts/Leftover.cs"));
        // Nor does the deletion reach HEAD through the replayed commit.
        assert_eq!(
            show(&w.source, &["show", &format!("HEAD:{CHECK}")]),
            CANONICAL.trim()
        );
    });
}
