//! `workspace-lease-replay-baseline.test.ts`: commit replay, and the salvage branch that uses the
//! same listing, carry only the commits made in the lease after its baseline. Real repositories.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease_b.rs"]
mod support;

use std::rc::Rc;

use common::{TempDir, run};
use sb_workspace::agents::multi::workspace_change_review::default_runner;
use support::*;

const SPICE: &str = "Assets/Scripts/SpiceRack.cs";
const JAR: &str = "Assets/Scripts/Jar.cs";

fn commit(root: &str, message: &str) -> String {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
    git(root, &["rev-parse", "HEAD"])
}

struct Bakery {
    _source: TempDir,
    _lease_root: TempDir,
    source: String,
    lease_root: String,
}

impl Bakery {
    fn new() -> Self {
        let (source_dir, lease_dir) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let (source, lease_root) = (source_dir.path(), lease_dir.path());
        git(&source, &["init", "-q"]);
        git(&source, &["config", "core.autocrlf", "false"]);
        git(&source, &["config", "user.email", "a@b"]);
        git(&source, &["config", "user.name", "t"]);
        git(&source, &["config", "commit.gpgsign", "false"]);
        write(&source, SPICE, "one jar\n");
        commit(&source, "init");
        write(&source, SPICE, "one jar, with a slip in it\n");
        commit(&source, "a commit the user will rewrite");
        Bakery {
            _source: source_dir,
            _lease_root: lease_dir,
            source,
            lease_root,
        }
    }

    async fn lease(&self) -> Rc<dyn WorkspaceLease> {
        manager_over(&self.source, &self.lease_root)
            .acquire_lease(request("t"))
            .await
            .unwrap()
    }

    fn amend(&self) -> String {
        write(&self.source, SPICE, "one jar, corrected\n");
        git(
            &self.source,
            &["commit", "-qa", "--amend", "-m", "rewritten"],
        );
        git(&self.source, &["rev-parse", "HEAD"])
    }

    fn head(&self) -> String {
        git(&self.source, &["rev-parse", "HEAD"])
    }

    fn log(&self, count: &str) -> String {
        git(&self.source, &["log", count, "--format=%s"])
    }

    fn in_source(&self, rel: &str) -> String {
        text(&format!("{}/{rel}", self.source))
    }

    /// The owner dies without release(); a later process salvages it from a root no manager has
    /// salvaged yet.
    async fn crash_and_salvage(
        &self,
        lease_path: &str,
        drop_baseline: bool,
        runner: Option<WorkspaceCommandRunner>,
    ) -> (TempDir, String) {
        abandon(lease_path);
        let root = TempDir::new().unwrap();
        let moved = root.join(&basename(lease_path));
        std::fs::rename(lease_path, &moved).unwrap();
        let mut sidecar = read_record(&format!("{lease_path}.seed.json"));
        if drop_baseline {
            assert!(sidecar.remove("baseline").is_some());
        }
        write_record(&format!("{moved}.seed.json"), sidecar);
        let next = WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
            command_runner: runner,
            ..options(&self.source, &root.path())
        })
        .unwrap();
        // Waits for the salvage.
        next.acquire_lease(request("after"))
            .await
            .unwrap()
            .release()
            .await
            .unwrap();
        (root, moved)
    }
}

fn salvage_branches(repo: &str) -> String {
    git(repo, &["branch", "--list", "lease-salvage/*"])
}

fn salvaged_with(repo: &str, commit: &str) -> bool {
    git(
        repo,
        &["branch", "--list", "lease-salvage/*", "--contains", commit],
    )
    .contains("lease-salvage/")
}

#[test]
fn does_not_bring_back_an_amended_commit_when_the_worker_committed_nothing() {
    run(async {
        let bakery = Bakery::new();
        let lease = bakery.lease().await;
        let head = bakery.amend();

        let result = publish(&lease).await;

        assert_eq!(bakery.head(), head);
        assert_eq!(
            git(&bakery.source, &["status", "--porcelain", "--", "Assets"]),
            ""
        );
        assert!(result.commits_replayed.is_none());
        assert_eq!(salvage_branches(&bakery.source), "");
    });
}

#[test]
fn replays_the_workers_commit_alone_when_the_user_dropped_one_of_theirs() {
    run(async {
        let bakery = Bakery::new();
        let lease = bakery.lease().await;
        write(&lease.path(), JAR, "a jar\n");
        commit(&lease.path(), "feat: jar");
        git(&bakery.source, &["reset", "-q", "--hard", "HEAD~1"]);

        let result = publish(&lease).await;

        assert_eq!(
            git(&bakery.source, &["log", "--format=%s"]),
            "feat: jar\ninit"
        );
        assert_eq!(
            git(
                &bakery.source,
                &["show", "HEAD:Assets/Scripts/SpiceRack.cs"]
            ),
            "one jar"
        );
        let replayed = result.commits_replayed.unwrap();
        assert_eq!((replayed.replayed, replayed.skipped), (1.0, 0.0));
    });
}

#[test]
fn counts_from_the_leases_baseline_past_the_commit_that_carries_the_uncommitted_state() {
    run(async {
        let bakery = Bakery::new();
        write(&bakery.source, JAR, "the user's uncommitted jar\n");
        let lease = bakery.lease().await;
        let head = bakery.amend();

        publish(&lease).await;

        assert_eq!(bakery.head(), head);
        assert_eq!(salvage_branches(&bakery.source), "");
    });
}

#[test]
fn does_not_bring_back_an_amended_commit_when_a_crashed_owners_lease_is_salvaged() {
    run(async {
        let bakery = Bakery::new();
        let lease = bakery.lease().await;
        let head = bakery.amend();

        bakery.crash_and_salvage(&lease.path(), false, None).await;

        assert_eq!(bakery.head(), head);
        assert_eq!(bakery.in_source(SPICE), "one jar, corrected\n");
        assert_eq!(salvage_branches(&bakery.source), "");
    });
}

/// The user commits while the lease runs; the lease takes it in with `take`.
fn take_in(bakery: &Bakery, lease: &Rc<dyn WorkspaceLease>, take: &[&str]) {
    write(&bakery.source, SPICE, "one jar, a mid-run slip\n");
    commit(&bakery.source, "user mid-run");
    let branch = git(&bakery.source, &["branch", "--show-current"]);
    let mut args = take.to_vec();
    args.push(&branch);
    git(&lease.path(), &args);
}

fn worker_commit(lease: &Rc<dyn WorkspaceLease>) -> String {
    write(&lease.path(), JAR, "a jar\n");
    commit(&lease.path(), "feat: jar")
}

#[test]
fn does_not_put_it_back_after_the_user_dropped_it_however_it_came_in() {
    for take in [&["merge", "-q", "--ff-only"][..], &["cherry-pick", "--ff"]] {
        run(async move {
            let bakery = Bakery::new();
            let lease = bakery.lease().await;
            take_in(&bakery, &lease, take);
            let worker = worker_commit(&lease);
            let head = git(&bakery.source, &["rev-parse", "HEAD~1"]);
            git(&bakery.source, &["reset", "-q", "--hard", "HEAD~1"]);

            let result = publish(&lease).await;

            assert_eq!(bakery.head(), head, "{take:?}");
            assert_eq!(result.commits_replayed.unwrap().replayed, 0.0);
            assert!(salvaged_with(&bakery.source, &worker));
        });
    }
}

#[test]
fn does_not_put_its_content_back_when_the_user_moved_it_off_the_branch_and_a_ref_holds_it() {
    let holds: [&[&str]; 3] = [
        &["branch", "later"],
        &["tag", "later"],
        &["update-ref", "refs/remotes/origin/later", "HEAD"],
    ];
    for hold in holds {
        run(async move {
            let bakery = Bakery::new();
            let lease = bakery.lease().await;
            take_in(&bakery, &lease, &["merge", "-q", "--ff-only"]);
            write(
                &lease.path(),
                SPICE,
                "one jar, a mid-run slip\nand the worker's line\n",
            );
            let worker = commit(&lease.path(), "feat: rack");
            git(&bakery.source, hold);
            git(&bakery.source, &["reset", "-q", "--hard", "HEAD~1"]);
            let head = bakery.head();

            let result = publish(&lease).await;

            assert_eq!(bakery.head(), head, "{hold:?}");
            assert_eq!(result.commits_replayed.unwrap().replayed, 0.0);
            assert!(salvaged_with(&bakery.source, &worker));
        });
    }
}

#[test]
fn replays_the_workers_commit_in_a_project_that_keeps_no_reflogs() {
    run(async {
        let bakery = Bakery::new();
        git(
            &bakery.source,
            &["config", "core.logAllRefUpdates", "false"],
        );
        let lease = bakery.lease().await;
        worker_commit(&lease);

        let result = publish(&lease).await;

        assert_eq!(bakery.log("-1"), "feat: jar");
        let replayed = result.commits_replayed.unwrap();
        assert_eq!((replayed.replayed, replayed.skipped), (1.0, 0.0));
    });
}

#[test]
fn replays_the_workers_commit_rebased_onto_a_commit_the_user_still_has() {
    run(async {
        let bakery = Bakery::new();
        let lease = bakery.lease().await;
        worker_commit(&lease);
        take_in(&bakery, &lease, &["rebase", "-q"]);
        git(
            &lease.path(),
            &[
                "commit",
                "-q",
                "--amend",
                "-m",
                "feat: jar, amended in the lease",
            ],
        );

        let result = publish(&lease).await;

        assert_eq!(
            bakery.log("-2"),
            "feat: jar, amended in the lease\nuser mid-run"
        );
        let replayed = result.commits_replayed.unwrap();
        assert_eq!((replayed.replayed, replayed.skipped), (1.0, 0.0));
    });
}

#[test]
fn an_unknown_baseline_leaves_the_users_branch_alone_and_keeps_the_commits_on_a_salvage_branch() {
    run(async {
        let bakery = Bakery::new();
        let lease = bakery.lease().await;
        write(&lease.path(), JAR, "a jar\n");
        let worker = commit(&lease.path(), "feat: jar");
        let head = bakery.head();

        bakery.crash_and_salvage(&lease.path(), true, None).await;

        assert_eq!(bakery.head(), head);
        assert!(salvaged_with(&bakery.source, &worker));
        // The file itself is still published.
        assert_eq!(bakery.in_source(JAR), "a jar\n");
    });
}

#[test]
fn salvage_puts_a_commit_it_could_not_replay_on_a_salvage_branch() {
    run(async {
        let bakery = Bakery::new();
        let lease = bakery.lease().await;
        write(&lease.path(), SPICE, "the worker's rack\n");
        let worker = commit(&lease.path(), "feat: rack");
        // A conflict, so nothing is replayed.
        write(&bakery.source, SPICE, "the user's rack\n");

        bakery.crash_and_salvage(&lease.path(), false, None).await;

        assert!(salvaged_with(&bakery.source, &worker));
    });
}

#[test]
fn leaves_the_crashed_lease_in_place_when_the_salvage_branch_cannot_be_made() {
    run(async {
        let bakery = Bakery::new();
        let lease = bakery.lease().await;
        write(&lease.path(), JAR, "a jar\n");
        commit(&lease.path(), "feat: jar");

        let real = default_runner();
        let no_branch: WorkspaceCommandRunner = Rc::new(move |spec: WorkspaceCommandParams| {
            if has(&spec.args, "branch") {
                answer(1, "", "locked")
            } else {
                real(spec)
            }
        });
        let (_root, moved) = bakery
            .crash_and_salvage(&lease.path(), true, Some(no_branch))
            .await;

        assert!(there(&moved));
    });
}

// ---- submodule commits follow the same rule ------------------------------------------------------

const SUB: &str = "Packages/Pantry";
const SHELF: &str = "Packages/Pantry/Shelf.cs";

/// A bakery with a pantry as a submodule; both its commits are in the library.
fn with_pantry() -> (Bakery, TempDir) {
    let bakery = Bakery::new();
    let library = TempDir::new().unwrap();
    let lib = library.path();
    git(&lib, &["init", "-q"]);
    // Clones take their line endings from the machine's git (CRLF on Windows).
    write(&lib, ".gitattributes", "* -text\n");
    write(&lib, "Shelf.cs", "one shelf\n");
    commit(&lib, "shelf");
    write(&lib, "Shelf.cs", "two shelves\n");
    commit(&lib, "a submodule commit the user will drop");
    git(&bakery.source, &["submodule", "add", "-q", &lib, SUB]);
    git(
        &project_sub(&bakery),
        &["config", "commit.gpgsign", "false"],
    );
    git(&project_sub(&bakery), &["config", "user.email", "a@b"]);
    git(&project_sub(&bakery), &["config", "user.name", "t"]);
    commit(&bakery.source, "add the pantry");
    (bakery, library)
}

fn project_sub(bakery: &Bakery) -> String {
    format!("{}/{SUB}", bakery.source)
}

fn commit_in_lease_sub(lease: &Rc<dyn WorkspaceLease>) -> String {
    write(&lease.path(), "Packages/Pantry/Hook.cs", "a hook\n");
    commit(&format!("{}/{SUB}", lease.path()), "feat: hook")
}

#[test]
fn replays_the_workers_submodule_commit() {
    run(async {
        let (bakery, _library) = with_pantry();
        let lease = bakery.lease().await;
        commit_in_lease_sub(&lease);

        let result = publish(&lease).await;

        assert_eq!(
            git(&project_sub(&bakery), &["log", "-1", "--format=%s"]),
            "feat: hook"
        );
        let submodules = result.commits_replayed.unwrap().submodules.unwrap();
        assert_eq!(submodules.len(), 1);
        assert_eq!(submodules[0].path, SUB);
        assert_eq!(submodules[0].replayed, 1.0);
        assert_eq!(submodules[0].note, None);
    });
}

#[test]
fn does_not_move_the_submodule_forward_to_a_commit_the_user_dropped() {
    run(async {
        let (bakery, _library) = with_pantry();
        let lease = bakery.lease().await;
        let sub = project_sub(&bakery);
        git(&sub, &["reset", "-q", "--hard", "HEAD~1"]);
        let head = git(&sub, &["rev-parse", "HEAD"]);

        publish(&lease).await;

        assert_eq!(git(&sub, &["rev-parse", "HEAD"]), head);
        assert_eq!(bakery.in_source(SHELF), "one shelf\n");
        assert_eq!(salvage_branches(&sub), "");
    });
}

#[test]
fn does_not_bring_back_a_user_commit_the_leases_submodule_took_in_during_the_run() {
    run(async {
        let (bakery, _library) = with_pantry();
        let lease = bakery.lease().await;
        let sub = project_sub(&bakery);
        let lease_sub = format!("{}/{SUB}", lease.path());
        write(&bakery.source, SHELF, "three shelves\n");
        git(&sub, &["commit", "-qam", "user mid-run"]);
        git(&lease_sub, &["fetch", "-q", &sub, "HEAD"]);
        git(&lease_sub, &["merge", "-q", "--ff-only", "FETCH_HEAD"]);
        let worker = commit_in_lease_sub(&lease);
        git(&sub, &["reset", "-q", "--hard", "HEAD~1"]);
        let head = git(&sub, &["rev-parse", "HEAD"]);

        publish(&lease).await;

        assert_eq!(git(&sub, &["rev-parse", "HEAD"]), head);
        assert!(salvaged_with(&sub, &worker));
    });
}

#[test]
fn keeps_a_worker_commit_built_on_a_dropped_one_in_the_submodule() {
    run(async {
        let (bakery, _library) = with_pantry();
        let lease = bakery.lease().await;
        let sub = project_sub(&bakery);
        let worker = commit_in_lease_sub(&lease);
        git(&sub, &["reset", "-q", "--hard", "HEAD~1"]);
        let head = git(&sub, &["rev-parse", "HEAD"]);

        let result = publish(&lease).await;

        assert_eq!(git(&sub, &["rev-parse", "HEAD"]), head);
        let submodules = result.commits_replayed.unwrap().submodules.unwrap();
        assert_eq!(submodules[0].path, SUB);
        assert_eq!(submodules[0].replayed, 0.0);
        assert!(salvaged_with(&sub, &worker));
    });
}
