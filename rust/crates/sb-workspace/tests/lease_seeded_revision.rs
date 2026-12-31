//! `workspace-lease-seeded-revision.test.ts`: a commit that lands in the project while a lease is
//! being seeded is not overwritten when the lease commits. Real repositories; the commit is made
//! from inside the seeding, at the git call it has to land after.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease_b.rs"]
mod support;

use std::cell::Cell;
use std::rc::Rc;

use common::{TempDir, run};
use sb_js::json::Value;
use sb_workspace::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_workspace::agents::multi::workspace_lease_manager::set_after_copy;
use support::*;

const SPICE: &str = "Assets/Scripts/SpiceRack.cs";
const LID: &str = "Assets/Scripts/Lid.cs";
const NOTE: &str = "Packages/Pantry/Shelf.cs";
const LABELLED: &str = "one jar and a label\n";

fn commit_everything(source: &str, message: &str) {
    git(source, &["add", "-A"]);
    git(source, &["commit", "-qm", message]);
}

fn identify(repo: &str) {
    git(repo, &["config", "user.email", "a@b"]);
    git(repo, &["config", "user.name", "t"]);
    git(repo, &["config", "commit.gpgsign", "false"]);
}

struct Pantry {
    _source: TempDir,
    _lease_root: TempDir,
    source: String,
    lease_root: String,
}

impl Pantry {
    fn new() -> Self {
        let (source_dir, lease_dir) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (source, lease_root) = (source_dir.path(), lease_dir.path());
        write(&source, SPICE, "one jar\n");
        git(&source, &["init", "-q"]);
        identify(&source);
        git(&source, &["config", "core.autocrlf", "false"]);
        commit_everything(&source, "init");
        Pantry {
            _source: source_dir,
            _lease_root: lease_dir,
            source,
            lease_root,
        }
    }

    fn file(&self, rel: &str) -> String {
        common::native(format!("{}/{rel}", self.source))
    }

    fn read(&self, rel: &str) -> String {
        text(&self.file(rel))
    }

    fn save(&self, rel: &str, body: &str) {
        write(&self.source, rel, body);
    }

    /// A manager that runs `act(source)` once around the first git call `at` picks.
    fn acting(
        &self,
        at: fn(&[String]) -> bool,
        when: When,
        act: fn(&str),
    ) -> WorkspaceLeaseManager {
        let source = self.source.clone();
        manager_running(
            &self.source,
            &self.lease_root,
            acting(at, when, move || act(&source)),
        )
    }

    fn manager(&self) -> WorkspaceLeaseManager {
        manager_over(&self.source, &self.lease_root)
    }
}

fn checkout(args: &[String]) -> bool {
    has(args, "worktree") && has(args, "add")
}

fn status_listing(args: &[String]) -> bool {
    has(args, "status") && has(args, "--porcelain=v1")
}

/// The worker writes `content` over its copy and the lease publishes.
async fn publish_over(manager: &WorkspaceLeaseManager, content: &str) -> WorkspaceCommitResult {
    let lease = manager.acquire_lease(request("t")).await.unwrap();
    write(&lease.path(), SPICE, content);
    publish(&lease).await
}

fn commits_two_jars(source: &str) {
    write(source, SPICE, "two jars, committed during seeding\n");
    commit_everything(source, "the user's commit");
}

#[test]
fn keeps_a_commit_made_after_the_leases_checkout() {
    run(async {
        let pantry = Pantry::new();
        let manager = pantry.acting(checkout, When::After, commits_two_jars);

        let result = publish_over(&manager, LABELLED).await;

        assert_eq!(pantry.read(SPICE), "two jars, committed during seeding\n");
        assert_eq!(result.conflicts, [SPICE]);
        assert_eq!(
            git(&pantry.source, &["status", "--porcelain", "--", "Assets"]),
            ""
        );
    });
}

#[test]
fn keeps_an_edit_that_was_uncommitted_before_seeding_and_committed_during_it() {
    run(async {
        let pantry = Pantry::new();
        pantry.save(SPICE, "two jars, edited before the lease\n");
        let manager = pantry.acting(checkout, When::After, |source| {
            commit_everything(source, "the user's commit");
        });

        let result = publish_over(&manager, LABELLED).await;

        assert_eq!(pantry.read(SPICE), "two jars, edited before the lease\n");
        assert_eq!(result.conflicts, [SPICE]);
    });
}

#[test]
fn does_not_bring_back_a_file_whose_deletion_was_committed_during_seeding() {
    run(async {
        let pantry = Pantry::new();
        rm(&pantry.file(SPICE));
        let manager = pantry.acting(checkout, When::After, |source| {
            commit_everything(source, "remove the rack");
        });

        let result = publish_over(&manager, LABELLED).await;

        assert!(!there(&pantry.file(SPICE)));
        assert_eq!(result.conflicts, [SPICE]);
    });
}

#[test]
fn keeps_a_commit_made_after_a_temp_copy_lease_copied_the_file() {
    run(async {
        let pantry = Pantry::new();
        let done = Cell::new(false);
        let (source, in_project) = (pantry.source.clone(), pantry.file(SPICE));
        set_after_copy(Some(Rc::new(move |from: &str| {
            if done.get() || from != in_project {
                return;
            }
            done.set(true);
            commits_two_jars(&source);
        })));
        let manager = WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
            prefer_git_worktree: Some(false),
            ..options(&pantry.source, &pantry.lease_root)
        })
        .unwrap();

        let result = publish_over(&manager, LABELLED).await;
        set_after_copy(None);

        assert_eq!(pantry.read(SPICE), "two jars, committed during seeding\n");
        assert_eq!(result.conflicts, [SPICE]);
    });
}

/// A library with one shelf, wired into the pantry as a submodule.
fn add_pantry_submodule(pantry: &Pantry) -> TempDir {
    let library = TempDir::new().unwrap();
    let lib = library.path();
    git(&lib, &["init", "-q"]);
    // Clones take their line endings from the machine's git (CRLF on Windows).
    write(&lib, ".gitattributes", "* -text\n");
    write(&lib, "Shelf.cs", "one shelf\n");
    git(&lib, &["add", "-A"]);
    git(&lib, &["commit", "-qm", "shelf"]);
    git(
        &pantry.source,
        &["submodule", "add", "-q", &lib, "Packages/Pantry"],
    );
    identify(&pantry.file("Packages/Pantry"));
    commit_everything(&pantry.source, "add the pantry");
    library
}

fn commits_the_shelf(source: &str) {
    git(
        &format!("{source}/Packages/Pantry"),
        &["commit", "-qam", "the user's shelf"],
    );
    commit_everything(source, "record the shelf");
}

#[test]
fn keeps_a_submodule_commit_made_during_seeding() {
    run(async {
        let pantry = Pantry::new();
        let _library = add_pantry_submodule(&pantry);
        pantry.save(NOTE, "two shelves, edited before the lease\n");
        let manager = pantry.acting(status_listing, When::Before, commits_the_shelf);
        let lease = manager.acquire_lease(request("t")).await.unwrap();
        let in_lease = format!("{}/{NOTE}", lease.path());
        assert_eq!(text(&in_lease), "one shelf\n");
        write(&lease.path(), NOTE, "one shelf and a label\n");

        let result = publish(&lease).await;

        assert_eq!(pantry.read(NOTE), "two shelves, edited before the lease\n");
        assert_eq!(result.conflicts, [NOTE]);
    });
}

#[test]
fn still_publishes_over_a_commit_the_lease_did_receive() {
    run(async {
        let pantry = Pantry::new();
        let manager = pantry.acting(checkout, When::Before, |source| {
            write(source, SPICE, "two jars, committed before the checkout\n");
            commit_everything(source, "the user's commit");
        });

        let result = publish_over(&manager, "two jars and a label\n").await;

        assert!(result.conflicts.is_empty());
        assert_eq!(pantry.read(SPICE), "two jars and a label\n");
    });
}

#[test]
fn judges_an_uncommitted_file_the_lease_was_seeded_with_by_those_bytes() {
    run(async {
        let pantry = Pantry::new();
        pantry.save(SPICE, "two jars, uncommitted\n");
        let lease = pantry.manager().acquire_lease(request("t")).await.unwrap();
        // Re-saved with the same bytes while the worker ran.
        touch(&pantry.file(SPICE), 5000);
        write(&lease.path(), SPICE, "two jars and a label\n");

        let result = publish(&lease).await;

        assert!(result.conflicts.is_empty());
        assert_eq!(pantry.read(SPICE), "two jars and a label\n");
    });
}

/// The owner dies without release(); the lease waits under a root no manager has salvaged yet.
fn orphan(lease_path: &str) -> (TempDir, String) {
    abandon(lease_path);
    let root = TempDir::new().unwrap();
    let moved = root.join(&basename(lease_path));
    std::fs::rename(lease_path, &moved).unwrap();
    std::fs::rename(
        format!("{lease_path}.seed.json"),
        format!("{moved}.seed.json"),
    )
    .unwrap();
    (root, moved)
}

/// The owner dies and a later process salvages the lease.
async fn crash_and_salvage(pantry: &Pantry, lease_path: &str) {
    let (root, _moved) = orphan(lease_path);
    let next = manager_over(&pantry.source, &root.path());
    // Waits for the salvage.
    next.acquire_lease(request("after"))
        .await
        .unwrap()
        .release()
        .await
        .unwrap();
}

#[test]
fn a_seed_of_the_previous_version_is_not_trusted_for_the_revision_it_names() {
    run(async {
        let pantry = Pantry::new();
        let lease = pantry.manager().acquire_lease(request("t")).await.unwrap();
        write(&lease.path(), SPICE, LABELLED);
        // As the previous version left it after a commit landed during seeding: the stamp from
        // before, and the revision from after.
        commits_two_jars(&pantry.source);
        let sidecar = format!("{}.seed.json", lease.path());
        let mut kept = read_record(&sidecar);
        kept.remove("seedRevision");
        kept.remove("baseline");
        kept.insert("seedHead", git(&pantry.source, &["rev-parse", "HEAD"]));
        write_record(&sidecar, kept);

        crash_and_salvage(&pantry, &lease.path()).await;

        assert_eq!(pantry.read(SPICE), "two jars, committed during seeding\n");
    });
}

/// The sidecar as the previous version wrote it: the HEAD read after seeding under `seedHead`, no
/// baseline, and for each of `rels` the project file's real stamp (a commit made while the lease
/// was being seeded moved none), with no entry for one the project did not have.
fn as_the_previous_version_wrote_it(pantry: &Pantry, lease_path: &str, rels: &[&str]) {
    let sidecar = format!("{lease_path}.seed.json");
    let mut kept = read_record(&sidecar);
    kept.remove("seedRevision");
    kept.remove("baseline");
    let seeded: Vec<Value> = kept
        .remove("sourceSeed")
        .unwrap()
        .as_array()
        .unwrap()
        .to_vec();
    let stamps: Vec<Value> = seeded
        .into_iter()
        .filter_map(|entry| {
            let rel = entry.as_array().unwrap()[0].as_str().unwrap().to_string();
            if !rels.contains(&rel.as_str()) {
                return Some(entry);
            }
            let file = pantry.file(&rel);
            let now = std::fs::metadata(&file).ok()?;
            let (seconds, nanos) = sb_log::node_fs::mtime(&now);
            let mtime = seconds as f64 * 1e3 + nanos as f64 / 1e6;
            let changed = sb_log::node_fs::times_ns(&now, &file).unwrap().1;
            let ctime =
                (changed / 1_000_000_000) as f64 * 1e3 + (changed % 1_000_000_000) as f64 / 1e6;
            Some(Value::Array(vec![
                Value::from(rel),
                Value::from(mtime),
                Value::from(now.len() as f64),
                Value::from(ctime),
                Value::from(0.0),
            ]))
        })
        .collect();
    kept.insert("seedHead", git(&pantry.source, &["rev-parse", "HEAD"]));
    kept.insert("sourceSeed", Value::Array(stamps));
    write_record(&sidecar, kept);
}

/// The suite of the previous version's leases starts with a second file.
fn with_lid() -> Pantry {
    let pantry = Pantry::new();
    pantry.save(LID, "one lid\n");
    commit_everything(&pantry.source, "add the lid");
    pantry
}

/// An uncommitted edit, committed by the user after the lease's checkout.
async fn seeded_around_the_commit(pantry: &Pantry) -> Rc<dyn WorkspaceLease> {
    pantry.save(SPICE, "two jars, edited before the lease\n");
    let manager = pantry.acting(checkout, When::After, |source| {
        git(source, &["add", "--", SPICE]);
        git(source, &["commit", "-qm", "the user's commit"]);
    });
    manager.acquire_lease(request("t")).await.unwrap()
}

#[test]
fn a_previous_versions_lease_keeps_the_committed_edit_and_the_workers_copy_for_review() {
    run(async {
        let pantry = with_lid();
        let lease = seeded_around_the_commit(&pantry).await;
        write(&lease.path(), SPICE, LABELLED);
        as_the_previous_version_wrote_it(&pantry, &lease.path(), &[SPICE]);

        crash_and_salvage(&pantry, &lease.path()).await;

        assert_eq!(pantry.read(SPICE), "two jars, edited before the lease\n");
        let name = basename(&lease.path());
        let kept = pantry.file(&format!(
            ".strada/lease-conflicts/orphan-{}/{SPICE}",
            name.get(..8).unwrap()
        ));
        assert_eq!(text(&kept), LABELLED);
    });
}

#[test]
fn a_previous_versions_lease_does_not_bring_back_a_file_deleted_during_seeding() {
    run(async {
        let pantry = with_lid();
        rm(&pantry.file(SPICE));
        let manager = pantry.acting(checkout, When::After, |source| {
            commit_everything(source, "remove the rack");
        });
        let lease = manager.acquire_lease(request("t")).await.unwrap();
        write(&lease.path(), SPICE, LABELLED);
        as_the_previous_version_wrote_it(&pantry, &lease.path(), &[SPICE]);

        crash_and_salvage(&pantry, &lease.path()).await;

        assert!(!there(&pantry.file(SPICE)));
    });
}

#[test]
fn a_previous_versions_lease_keeps_it_when_the_worker_rewrote_its_copy_back() {
    run(async {
        let pantry = with_lid();
        let lease = seeded_around_the_commit(&pantry).await;
        write(&lease.path(), SPICE, "one jar\n");
        as_the_previous_version_wrote_it(&pantry, &lease.path(), &[SPICE]);

        crash_and_salvage(&pantry, &lease.path()).await;

        assert_eq!(pantry.read(SPICE), "two jars, edited before the lease\n");
    });
}

#[test]
fn a_previous_versions_lease_still_publishes_over_uncommitted_work_it_was_given() {
    run(async {
        let pantry = with_lid();
        // Seeded uncommitted, so the lease holds it in its seed commit and not in its checkout.
        pantry.save(LID, "a lid the user had not committed\n");
        let lease = seeded_around_the_commit(&pantry).await;
        write(&lease.path(), LID, "a lid with a label\n");
        identify(&lease.path());
        git(&lease.path(), &["commit", "-qam", "feat: lid"]);
        as_the_previous_version_wrote_it(&pantry, &lease.path(), &[SPICE]);

        crash_and_salvage(&pantry, &lease.path()).await;

        assert_eq!(pantry.read(LID), "a lid with a label\n");
        assert_eq!(pantry.read(SPICE), "two jars, edited before the lease\n");
    });
}

#[test]
fn a_previous_versions_lease_keeps_every_change_for_review_when_its_log_is_gone() {
    run(async {
        let pantry = with_lid();
        let lease = pantry.manager().acquire_lease(request("t")).await.unwrap();
        write(&lease.path(), LID, "a lid with a label\n");
        as_the_previous_version_wrote_it(&pantry, &lease.path(), &[]);
        git(&lease.path(), &["reflog", "expire", "--expire=all", "HEAD"]);

        crash_and_salvage(&pantry, &lease.path()).await;

        assert_eq!(pantry.read(LID), "one lid\n");
    });
}

#[test]
fn a_previous_versions_lease_keeps_a_submodule_edit_committed_during_seeding() {
    run(async {
        let pantry = with_lid();
        let _library = add_pantry_submodule(&pantry);
        pantry.save(NOTE, "two shelves, edited before the lease\n");
        let manager = pantry.acting(status_listing, When::Before, commits_the_shelf);
        let lease = manager.acquire_lease(request("t")).await.unwrap();
        write(&lease.path(), NOTE, "one shelf and a label\n");
        as_the_previous_version_wrote_it(&pantry, &lease.path(), &[NOTE]);

        crash_and_salvage(&pantry, &lease.path()).await;

        assert_eq!(pantry.read(NOTE), "two shelves, edited before the lease\n");
    });
}
