//! `workspace-lease-commit.test.ts`, what the seed records and what a later process makes of a
//! crashed owner's lease.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/shop.rs"]
mod shop;
#[path = "common/lease_b.rs"]
mod support;

use std::cell::Cell;
use std::rc::Rc;

use sb_log::logger::get_log_ring_buffer;
use sb_workspace::agents::multi::lease_seed_sidecar::{
    PersistedLeaseSeed, SeedMap, SeedStamp, read_lease_seed, write_lease_seed,
};
use sb_workspace::agents::multi::workspace_lease_manager::{
    existed_at_seed, reconcile_seed_baseline, set_after_copy, stamp_unchanged,
};
use shop::*;

const ORPHAN: &str = "task-deadbeef-cafe-4bad-8fee-1234567890ab";

// reason: a folder whose entries cannot be looked at is a mode bit.
#[cfg(unix)]
#[test]
fn acquires_a_lease_when_one_project_directory_cannot_be_stat_walked() {
    const ROUTE: &str = "Assets/Scripts/Route.cs";
    let shop = Shop::new();
    shop.put("Assets/Sealed/Secret.cs", "sealed");
    shop.commit_all("init");
    // Its files can be listed, and none of them looked at.
    chmod(&shop.at("Assets/Sealed"), 0o444);
    run(async move {
        let lease = shop.worktree().await;
        write(&lease.path(), ROUTE, "namespace Caravan { }");
        let result = publish(&lease).await;
        chmod(&shop.at("Assets/Sealed"), 0o755);
        assert!(holds(&result.written, ROUTE));
        assert_eq!(shop.read(ROUTE), "namespace Caravan { }");
    });
}

#[test]
fn quarantines_a_crashed_predecessors_work_without_writing_into_the_project_removes_the_orphan() {
    const WORK: &str = "Assets/Scripts/NewWork.cs";
    let shop = Shop::new();
    let orphan = format!("{}/{ORPHAN}", shop.lease_root);
    write(&orphan, WORK, "new agent work");
    write(&orphan, EXISTING, "stale agent copy");
    shop.put(EXISTING, "user evolved this");
    run(async move {
        // Construction itself starts the salvage.
        let manager = shop.manager();
        until_gone(&orphan).await;
        assert!(!there(&shop.at(WORK)));
        assert_eq!(shop.read(EXISTING), "user evolved this");
        let kept = ".strada/lease-conflicts/orphan-task-dea";
        assert_eq!(shop.read(&format!("{kept}/{WORK}")), "new agent work");
        assert_eq!(shop.read(&format!("{kept}/{EXISTING}")), "stale agent copy");

        let request = temp_copy_request("post-salvage");
        let lease = manager.acquire_lease(request).await.unwrap();
        write(&lease.path(), "Assets/Scripts/AfterSalvage.cs", "ok");
        let result = publish(&lease).await;
        assert!(holds(&result.written, "Assets/Scripts/AfterSalvage.cs"));
    });
}

#[test]
fn a_lease_acquired_while_boot_salvage_is_still_running_waits_for_it() {
    const WORK: &str = "Assets/Scripts/Orphaned.cs";
    let shop = Shop::new();
    let orphan = format!(
        "{}/task-0badf00d-cafe-4bad-8fee-1234567890ab",
        shop.lease_root
    );
    write(&orphan, WORK, "orphan work");
    run(async move {
        let lease = shop.copy().await;
        assert!(!there(&orphan));
        let kept = shop.read(&format!(".strada/lease-conflicts/orphan-task-0ba/{WORK}"));
        assert_eq!(kept, "orphan work");
        lease.release().await.unwrap();
    });
}

/// The owner dies without release(), and its lease is found under a root no manager of this
/// process has salvaged. The lease's new path.
fn crash(lease_path: &str, root: &TempDir) -> String {
    abandon(lease_path);
    let orphan = root.join(&basename(lease_path));
    let claim = format!("{lease_path}.claim.json");
    if there(&claim) {
        let mut record = read_record(&claim);
        record.insert("pid", 2_147_483_000.0);
        write_record(&claim, record);
        std::fs::rename(&claim, format!("{orphan}.claim.json")).unwrap();
    }
    let seed = format!("{lease_path}.seed.json");
    if there(&seed) {
        std::fs::rename(&seed, format!("{orphan}.seed.json")).unwrap();
    }
    std::fs::rename(lease_path, &orphan).unwrap();
    orphan
}

fn manager_at(shop: &Shop, root: &TempDir) -> WorkspaceLeaseManager {
    WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
        lease_root: Some(root.path()),
        ..shop.plain_options()
    })
    .unwrap()
}

async fn acquire_and_release(manager: &WorkspaceLeaseManager) {
    let lease = manager.acquire_lease(temp_copy_request("after")).await;
    lease.unwrap().release().await.unwrap();
}

#[test]
fn with_the_seed_maps_salvage_commits_the_crashed_owners_work_and_quarantines_real_conflicts() {
    const JAR: &str = "Assets/Scripts/SpiceJar.png";
    const USERS: &str = "Assets/Scripts/UserFile.cs";
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        let path = lease.path();
        assert!(there(&format!("{path}.seed.json")));
        assert!(!there(&format!("{path}/.strada-lease-seed.json")));
        write(&path, JAR, "agent work, not a stale copy");
        touch(&write(&path, EXISTING, "agent edit"), 5000);
        shop.put(USERS, "user evolved this");
        touch(&shop.at(USERS), 5000);
        touch(&write(&path, USERS, "agent copy"), 5000);
        let root = TempDir::new().unwrap();
        let orphan = crash(&path, &root);

        let next = manager_at(&shop, &root);
        until_gone(&orphan).await;

        assert_eq!(shop.read(JAR), "agent work, not a stale copy");
        assert_eq!(shop.read(EXISTING), "agent edit");
        assert_eq!(shop.read(USERS), "user evolved this");
        let id: String = basename(&orphan).chars().take(8).collect();
        let kept = format!("orphan-{id}");
        let kept = shop.read(&format!(".strada/lease-conflicts/{kept}/{USERS}"));
        assert_eq!(kept, "agent copy");
        assert!(!there(&shop.at(".strada-lease-seed.json")));
        // Waits for the end of the salvage.
        acquire_and_release(&next).await;
        assert!(!there(&format!("{orphan}.seed.json")));
    });
}

#[test]
fn a_lease_that_still_carries_its_seed_inside_the_workspace_is_salvaged_by_the_same_rules() {
    const WORK: &str = "Assets/Scripts/OldLayoutWork.cs";
    let shop = Shop::new();
    run(async move {
        let path = shop.copy().await.path();
        write(&path, WORK, "agent work");
        let inside = format!("{path}/.strada-lease-seed.json");
        std::fs::rename(format!("{path}.seed.json"), inside).unwrap();
        let root = TempDir::new().unwrap();
        let orphan = crash(&path, &root);
        let next = manager_at(&shop, &root);
        until_gone(&orphan).await;
        assert_eq!(shop.read(WORK), "agent work");
        assert!(!there(&shop.at(".strada-lease-seed.json")));
        acquire_and_release(&next).await;
    });
}

#[test]
fn a_lease_acquired_right_after_construction_is_seeded_after_salvage_has_written_the_work() {
    let shop = Shop::new();
    run(async move {
        let path = shop.copy().await.path();
        let work = |i: usize| format!("Assets/Scripts/Work{i}.cs");
        for i in 0..40 {
            write(&path, &work(i), format!("work {i}"));
        }
        let root = TempDir::new().unwrap();
        crash(&path, &root);
        let next = manager_at(&shop, &root);
        let request = temp_copy_request("boot");
        let fresh = next.acquire_lease(request).await.unwrap();
        for i in 0..40 {
            assert!(there(&format!("{}/{}", fresh.path(), work(i))), "{i}");
        }
        // An edit of one of them is the agent's work, not the user's conflict.
        touch(&write(&fresh.path(), &work(7), "edited"), 5000);
        let result = publish(&fresh).await;
        assert!(holds(&result.written, &work(7)));
        assert_eq!(result.conflicts, Vec::<String>::new());
    });
}

/// Salvages with a runner that answers everything, and waits for the prune that ends it.
async fn salvage(shop: &Shop) {
    let pruned = Rc::new(Cell::new(false));
    let seen = pruned.clone();
    let runner: WorkspaceCommandRunner = Rc::new(move |spec: WorkspaceCommandParams| {
        seen.set(seen.get() || has(&spec.args, "prune"));
        answer(0, "", "")
    });
    let _manager = WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
        command_runner: Some(runner),
        ..shop.plain_options()
    })
    .unwrap();
    for _ in 0..1000 {
        if pruned.get() {
            return;
        }
        sb_rt::sleep(5.0).await;
    }
    panic!("the salvage did not end");
}

#[test]
fn leaves_the_orphan_in_place_when_its_work_could_not_be_quarantined() {
    const WORK: &str = "Assets/Scripts/HoursOfWork.cs";
    let shop = Shop::new();
    let orphan = format!("{}/{ORPHAN}", shop.lease_root);
    let work = write(&orphan, WORK, "HOURS OF AGENT WORK");
    // The quarantine is a file, so nothing can be made under it.
    shop.put(".strada/lease-conflicts", "not a directory");
    run(async move {
        salvage(&shop).await;
        assert_eq!(text(&work), "HOURS OF AGENT WORK");
        assert!(!there(&shop.at(WORK)));
    });
}

#[test]
fn counts_only_files_actually_written_to_quarantine() {
    let shop = Shop::new();
    let orphan = format!("{}/{ORPHAN}", shop.lease_root);
    write(&orphan, "Assets/A.cs", "a");
    let second = write(&orphan, "Assets/B.cs", "b");
    let kept = ".strada/lease-conflicts/orphan-task-dea/Assets";
    std::fs::create_dir_all(shop.at(&format!("{kept}/B.cs"))).unwrap();
    run(async move {
        salvage(&shop).await;
        assert_eq!(shop.read(&format!("{kept}/A.cs")), "a");
        assert!(there(&second));
    });
}

/// Salvages one orphan that `prepare` made impossible to salvage; its warning tells `expected`.
fn left_in_place(prepare: impl Fn(&str), expected: [&str; 2]) {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &logs.join("test.log")).unwrap();
    let shop = Shop::new();
    let orphan = format!("{}/{ORPHAN}", shop.lease_root);
    write(&orphan, "Assets/A.cs", "a");
    prepare(&orphan);
    run(async move { salvage(&shop).await });
    let warning = "Orphaned workspace could not be salvaged — left in place";
    // The ring buffer is the process's: another case may have written to it.
    let told: Vec<String> = get_log_ring_buffer()
        .iter()
        .filter(|entry| entry.message == warning)
        .map(|entry| format!("{:?}", entry.meta))
        .collect();
    let named = |meta: &String| expected.iter().all(|part| meta.contains(part));
    assert!(told.iter().any(named), "{told:?}");
}

/// Not a case of the original's file: both names were recorded from it.
#[test]
fn the_salvage_names_the_error_that_stopped_it_as_node_does() {
    let ledger = r#"{"startedAt":1e300,"sourceRoot":"x","planned":["A.cs"]}"#;
    left_in_place(
        |orphan| std::fs::write(format!("{orphan}.commit.json"), ledger).unwrap(),
        ["Invalid time value", "RangeError"],
    );
    left_in_place(
        |orphan| std::fs::create_dir(format!("{orphan}.claim.json")).unwrap(),
        ["ERR_FS_EISDIR", "SystemError"],
    );
}

/// Not a case of the original's file: `copyFile` gives the copy its source's times first, and
/// an empty file has no bytes that would move them again.
#[test]
fn an_empty_file_is_published_with_the_time_it_had_in_the_lease() {
    const EMPTY: &str = "Assets/Scripts/Empty.cs";
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        stamp(&write(&lease.path(), EMPTY, ""), 1_600_000_000);
        publish(&lease).await;
        let found = std::fs::metadata(shop.at(EMPTY)).unwrap();
        assert_eq!(sb_log::node_fs::mtime(&found).0, 1_600_000_000);
    });
}

#[test]
fn keeps_the_pre_seed_stamp_for_a_file_that_moved_during_seeding() {
    let shop = Shop::new();
    run(async move {
        let target = shop.at(EXISTING);
        set_after_copy(Some(Rc::new(move |from: &str| {
            if from == target {
                std::fs::write(&target, "MAIN CONCURRENT EDIT").unwrap();
            }
        })));
        let lease = shop.copy().await;
        set_after_copy(None);
        write(&lease.path(), EXISTING, "WORKER BASE + FEATURE");
        let result = publish(&lease).await;
        assert_eq!(shop.read(EXISTING), "MAIN CONCURRENT EDIT");
        assert!(!holds(&result.written, EXISTING));
        assert!(holds(&result.conflicts, EXISTING));
    });
}

/// Rewrites a file and puts its times back exactly where they were.
fn rewrite_in_place(file: &str, body: &str) {
    let found = std::fs::metadata(file).unwrap();
    std::fs::write(file, body).unwrap();
    let times = std::fs::FileTimes::new()
        .set_accessed(found.accessed().unwrap())
        .set_modified(found.modified().unwrap());
    std::fs::File::open(file).unwrap().set_times(times).unwrap();
}

#[test]
fn publishes_a_worker_rewrite_that_preserved_the_seed_mtime() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        let in_lease = format!("{}/{EXISTING}", lease.path());
        assert_eq!(text(&in_lease), "original");
        rewrite_in_place(&in_lease, "rewritten by the worker");
        let result = publish(&lease).await;
        assert!(holds(&result.written, EXISTING));
        assert_eq!(shop.read(EXISTING), "rewritten by the worker");
    });
}

#[test]
fn still_leaves_an_untouched_file_alone() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        write(&lease.path(), "Assets/Scripts/New.cs", "new work");
        let result = publish(&lease).await;
        assert_eq!(result.written, ["Assets/Scripts/New.cs"]);
        assert_eq!(shop.read(EXISTING), "original");
    });
}

#[test]
fn publishes_a_worker_rewrite_that_preserved_both_the_seed_mtime_and_the_seed_size() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        let in_lease = format!("{}/{EXISTING}", lease.path());
        assert_eq!(text(&in_lease), "original");
        rewrite_in_place(&in_lease, "ORIGINAL");
        let result = publish(&lease).await;
        assert!(holds(&result.written, EXISTING));
        assert_eq!(shop.read(EXISTING), "ORIGINAL");
    });
}

fn seen(m: f64, s: f64, c: f64) -> SeedStamp {
    SeedStamp {
        m,
        s,
        c,
        absent: false,
        h: None,
    }
}

fn hashed(m: f64, s: f64, c: f64, h: &str) -> SeedStamp {
    SeedStamp {
        h: Some(h.repeat(64)),
        ..seen(m, s, c)
    }
}

fn map<const N: usize>(entries: [(&str, SeedStamp); N]) -> SeedMap {
    let entries = entries.into_iter();
    entries.map(|(rel, st)| (rel.to_owned(), st)).collect()
}

#[test]
fn a_stamp_answers_with_everything_it_recorded_and_an_older_seed_keeps_its_old_answer() {
    let seed = seen(10.0, 8.0, 20.0);
    let absent = SeedStamp {
        absent: true,
        ..seed.clone()
    };
    let old = seen(10.0, 8.0, f64::NAN);
    assert!(stamp_unchanged(Some(&seed), 10.0, 8.0, Some(20.0)));
    assert!(!stamp_unchanged(Some(&seed), 10.0, 8.0, Some(99.0)));
    assert!(stamp_unchanged(Some(&old), 10.0, 8.0, Some(99.0)));
    assert!(!stamp_unchanged(Some(&absent), 10.0, 8.0, Some(20.0)));
    assert!(!existed_at_seed(None));
    assert!(!existed_at_seed(Some(&absent)));
    assert!(existed_at_seed(Some(&seen(1.0, 1.0, 1.0))));
}

#[test]
fn creation_and_deletion_during_seeding_are_baseline_transitions_not_gaps() {
    let before = map([
        ("kept.cs", seen(1.0, 2.0, 3.0)),
        ("edited.cs", seen(1.0, 2.0, 3.0)),
        ("deleted.cs", seen(4.0, 5.0, 6.0)),
    ]);
    let mut after = map([
        ("kept.cs", seen(1.0, 2.0, 3.0)),
        ("edited.cs", seen(9.0, 2.0, 9.0)),
        ("created.cs", seen(7.0, 8.0, 9.0)),
    ]);
    assert_eq!(reconcile_seed_baseline(&before, &mut after), 3);
    assert_eq!(after.get("kept.cs"), Some(&seen(1.0, 2.0, 3.0)));
    assert_eq!(after.get("edited.cs"), Some(&seen(1.0, 2.0, 3.0)));
    assert_eq!(after.get("deleted.cs"), Some(&seen(4.0, 5.0, 6.0)));
    assert!(after.get("created.cs").unwrap().absent);
    assert!(!existed_at_seed(after.get("created.cs")));
}

#[test]
fn a_hash_taken_before_seeding_outlives_a_post_seed_stamp_that_settled_unread() {
    let known = hashed(1.0, 2.0, 3.0, "a");
    let before = map([("slow.cs", known.clone()), ("rewritten.cs", known.clone())]);
    let mut after = map([
        ("slow.cs", seen(1.0, 2.0, 3.0)),
        ("rewritten.cs", hashed(1.0, 2.0, 3.0, "b")),
    ]);
    // Without calling the first of them moved.
    assert_eq!(reconcile_seed_baseline(&before, &mut after), 1);
    assert_eq!(after.get("slow.cs"), Some(&known));
    assert_eq!(after.get("rewritten.cs"), Some(&known));
}

#[test]
fn keeps_an_explicitly_absent_path_across_the_sidecar_round_trip() {
    const APPEARED: &str = "Assets/AppearedDuringSeeding.cs";
    let shop = Shop::new();
    let lease = format!("{}/task-roundtrip", shop.lease_root);
    std::fs::create_dir_all(&lease).unwrap();
    let kept = ("Assets/Kept.cs", seen(1.0, 2.0, 3.0));
    let absent = SeedStamp {
        absent: true,
        ..seen(f64::NAN, f64::NAN, f64::NAN)
    };
    let seed = PersistedLeaseSeed {
        seed_head: Some("abc123".to_owned()),
        lease_seed: map([kept.clone()]),
        source_seed: map([kept, (APPEARED, absent)]),
        baseline: None,
        revision_unrecorded: false,
    };
    write_lease_seed(&lease, &seed);
    let back = read_lease_seed(&lease).unwrap();
    assert_eq!(back.seed_head.as_deref(), Some("abc123"));
    let kept = back.source_seed.get("Assets/Kept.cs");
    assert_eq!(kept, Some(&seen(1.0, 2.0, 3.0)));
    assert!(!existed_at_seed(back.source_seed.get(APPEARED)));
    assert!(back.source_seed.get(APPEARED).unwrap().absent);
}

#[test]
fn quarantines_the_workers_version_when_the_projects_copy_changed_under_the_same_size_and_mtime() {
    const AT: u64 = 1_600_000_000;
    let shop = Shop::with_repo();
    stamp(&shop.at(EXISTING), AT);
    run(async move {
        let lease = shop.worktree().await;
        shop.put(EXISTING, "PERSON!!");
        stamp(&shop.at(EXISTING), AT);
        let found = std::fs::metadata(shop.at(EXISTING)).unwrap();
        assert_eq!(sb_log::node_fs::mtime(&found), (1_600_000_000, 0));
        write(&lease.path(), EXISTING, "WORKER!!");
        let result = publish(&lease).await;
        assert_eq!(shop.read(EXISTING), "PERSON!!");
        assert!(!holds(&result.written, EXISTING));
        assert!(holds(&result.conflicts, EXISTING));
        assert_eq!(quarantined(&result, EXISTING), "WORKER!!");
    });
}

#[test]
fn a_changed_ctime_with_no_commit_to_check_against_keeps_the_projects_copy() {
    const LOOSE: &str = "Assets/Scripts/Untracked.cs";
    const AT: u64 = 1_600_000_000;
    let shop = Shop::new();
    shop.put(LOOSE, "the person's file");
    stamp(&shop.at(LOOSE), AT);
    run(async move {
        let lease = shop.copy().await;
        let changed = |file: &str| {
            let found = std::fs::metadata(file).unwrap();
            sb_log::node_fs::times_ns(&found, file).unwrap().1
        };
        let at_seed = changed(&shop.at(LOOSE));
        // Same size, the mtime put back, and no git to prove the bytes.
        shop.put(LOOSE, "the person's file");
        stamp(&shop.at(LOOSE), AT);
        assert_ne!(changed(&shop.at(LOOSE)), at_seed);
        write(&lease.path(), LOOSE, "the worker's version");
        let result = publish(&lease).await;
        assert_eq!(shop.read(LOOSE), "the person's file");
        assert!(holds(&result.conflicts, LOOSE));
        assert_eq!(quarantined(&result, LOOSE), "the worker's version");
    });
}

// reason: the change under test is a mode bit.
#[cfg(unix)]
#[test]
fn a_permission_change_that_moved_no_byte_is_not_a_conflict() {
    let shop = Shop::with_repo();
    run(async move {
        let lease = shop.worktree().await;
        chmod(&shop.at(EXISTING), 0o640);
        write(&lease.path(), EXISTING, "worker work");
        let result = publish(&lease).await;
        assert!(holds(&result.written, EXISTING));
        assert_eq!(shop.read(EXISTING), "worker work");
        assert_ne!(shop.git(&["status", "--porcelain", "--", EXISTING]), "");
    });
}
