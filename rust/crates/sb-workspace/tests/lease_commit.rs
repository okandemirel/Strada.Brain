//! `workspace-lease-commit.test.ts`, the write-back: what a commit publishes, refuses, keeps in
//! quarantine and puts back. The rest is in `lease_commit_replay.rs` and `lease_commit_seed.rs`.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/shop.rs"]
mod shop;
#[path = "common/lease_b.rs"]
mod support;

use common::Slashed as _;
use sb_js::json::Object;
use sb_workspace::agents::multi::workspace_lease_manager::{
    DEFAULT_WORKSPACE_COPY_EXCLUDES, is_already_gone,
};
use shop::*;

const NEW: &str = "Assets/Scripts/New.cs";
const ROUTE: &str = "Assets/Scripts/Route.cs";
const HERO: &str = "Assets/Sprites/Hero.png";
const HERO_META: &str = "Assets/Sprites/Hero.png.meta";
const BOSS: &str = "Assets/Sprites/Boss.png";
const BOSS_META: &str = "Assets/Sprites/Boss.png.meta";

fn default_excludes(shop: &Shop) -> WorkspaceLeaseManager {
    let excludes = DEFAULT_WORKSPACE_COPY_EXCLUDES.map(str::to_owned).to_vec();
    WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
        additional_excludes: Some(excludes),
        ..options(&shop.source, &shop.lease_root)
    })
    .unwrap()
}

#[test]
fn copies_a_file_the_agent_created_back_into_the_project() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        write(&lease.path(), ROUTE, "namespace Caravan { }");
        let result = publish(&lease).await;
        assert!(holds(&result.written, ROUTE));
        assert_eq!(shop.read(ROUTE), "namespace Caravan { }");
    });
}

#[test]
fn copies_a_modification_back() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        write(&lease.path(), EXISTING, "edited");
        let result = publish(&lease).await;
        assert!(holds(&result.written, EXISTING));
        assert_eq!(shop.read(EXISTING), "edited");
    });
}

#[test]
fn reports_untouched_files_as_neither_written_nor_conflicting() {
    let shop = Shop::new();
    run(async move {
        let result = publish(&shop.copy().await).await;
        assert_eq!(result.written, Vec::<String>::new());
        assert_eq!(result.conflicts, Vec::<String>::new());
    });
}

#[test]
fn refuses_to_overwrite_a_file_the_user_changed_while_the_agent_worked() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        write(&lease.path(), EXISTING, "agent version");
        shop.put(EXISTING, "user version");
        touch(&shop.at(EXISTING), 60_000);
        let result = publish(&lease).await;
        assert!(holds(&result.conflicts, EXISTING));
        assert!(!holds(&result.written, EXISTING));
        assert_eq!(shop.read(EXISTING), "user version");
    });
}

#[test]
fn never_deletes_from_the_project() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        rm(&format!("{}/{EXISTING}", lease.path()));
        publish(&lease).await;
        assert!(there(&shop.at(EXISTING)));
    });
}

#[test]
fn reports_a_commit_of_a_workspace_that_vanished_as_failed_not_as_nothing_to_publish() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        write(&lease.path(), NEW, "agent work");
        std::fs::remove_dir_all(lease.path()).unwrap();
        let result = publish(&lease).await;
        assert_eq!(result.written, Vec::<String>::new());
        let failed = result.failed.join("\n");
        assert!(
            failed.contains("workspace this run worked in no longer exists"),
            "{failed}"
        );
        assert!(!there(&shop.at(NEW)));
    });
}

#[test]
fn leaves_a_users_uncommitted_edit_alone_on_the_default_git_worktree_lease() {
    let shop = Shop::with_repo();
    shop.put(EXISTING, "user uncommitted work");
    run(async move {
        let request = WorkspaceLeaseRequest {
            worker_id: Some("42".to_owned()),
            ..request("task-42")
        };
        let lease = shop.git_manager(None).acquire_lease(request).await.unwrap();
        assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);
        write(&lease.path(), ROUTE, "class Route {}");
        let result = publish(&lease).await;
        assert_eq!(result.written, [ROUTE]);
        assert_eq!(shop.read(EXISTING), "user uncommitted work");
    });
}

#[test]
fn commits_an_agent_edit_on_a_git_worktree_lease() {
    let shop = Shop::with_repo();
    run(async move {
        let request = WorkspaceLeaseRequest {
            worker_id: Some("43".to_owned()),
            ..request("task-43")
        };
        let lease = shop.git_manager(None).acquire_lease(request).await.unwrap();
        write(&lease.path(), EXISTING, "agent edit");
        let result = publish(&lease).await;
        assert!(holds(&result.written, EXISTING));
        assert_eq!(shop.read(EXISTING), "agent edit");
    });
}

#[test]
fn does_not_push_excluded_build_directories_into_the_project() {
    let shop = Shop::new();
    run(async move {
        let manager = shop.git_manager(None);
        let lease = manager.acquire_lease(temp_copy_request("t")).await.unwrap();
        write(&lease.path(), "Library/ArtifactDB", "derived");
        let result = publish(&lease).await;
        assert!(!holds(&result.written, "Library/ArtifactDB"));
        assert!(!there(&shop.at("Library/ArtifactDB")));
    });
}

#[test]
fn treats_a_file_the_user_created_during_the_run_as_a_conflict() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        write(&lease.path(), NEW, "agent version");
        shop.put(NEW, "user version");
        let result = publish(&lease).await;
        assert!(holds(&result.conflicts, NEW));
        assert_eq!(shop.read(NEW), "user version");
    });
}

#[test]
fn creates_missing_directories_in_the_project() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        write(&lease.path(), "Assets/Editor/Tool.cs", "class Tool {}");
        let result = publish(&lease).await;
        assert!(holds(&result.written, "Assets/Editor/Tool.cs"));
        assert!(there(&shop.at("Assets/Editor/Tool.cs")));
    });
}

#[test]
fn keeps_committing_the_remaining_files_when_one_file_cannot_be_written() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        write(&lease.path(), "Assets/Scripts/Good.cs", "good");
        write(&lease.path(), "Assets/Scripts/Blocked.cs", "blocked");
        std::fs::create_dir_all(shop.at("Assets/Scripts/Blocked.cs")).unwrap();
        let result = publish(&lease).await;
        assert!(holds(&result.written, "Assets/Scripts/Good.cs"));
        assert_eq!(shop.read("Assets/Scripts/Good.cs"), "good");
        assert!(starts(&result.failed, "Assets/Scripts/Blocked.cs"));
    });
}

#[test]
fn quarantines_the_agents_version_of_conflicted_files_instead_of_destroying_it() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        write(&lease.path(), EXISTING, "agent version");
        shop.put(EXISTING, "user version");
        touch(&shop.at(EXISTING), 60_000);
        let result = publish(&lease).await;
        assert!(holds(&result.conflicts, EXISTING));
        assert_eq!(quarantined(&result, EXISTING), "agent version");
        assert_eq!(shop.read(EXISTING), "user version");
    });
}

#[test]
fn holds_a_meta_whose_asset_failed_before_the_write_phase_even_when_its_name_has_parentheses() {
    const ASSET: &str = "Assets/Sprites/Hero (1).png";
    const META: &str = "Assets/Sprites/Hero (1).png.meta";
    let shop = Shop::new();
    shop.put(ASSET, "v1");
    shop.put(META, "meta v1");
    run(async move {
        let lease = shop.copy().await;
        let asset = write(&lease.path(), ASSET, "v2");
        write(&lease.path(), META, "meta v2");
        make_unreadable(&asset);
        let result = lease.commit().await.unwrap().slashed();
        assert!(starts(&result.failed, &format!("{ASSET} (")));
        assert!(holds(&result.conflicts, META));
        assert!(!holds(&result.written, META));
        assert_eq!(shop.read(META), "meta v1");
        allow_all();
        lease.release().await.unwrap();
    });
}

#[test]
fn holds_a_meta_whose_asset_failed_during_the_write_phase() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        let asset = write(&lease.path(), BOSS, "pixels");
        write(&lease.path(), BOSS_META, "importer");
        // A new file is never read before the copy, so the copy itself fails.
        make_unreadable(&asset);
        let result = lease.commit().await.unwrap().slashed();
        assert!(starts(&result.failed, &format!("{BOSS} (")));
        assert!(!there(&shop.at(BOSS_META)));
        assert!(holds(&result.conflicts, BOSS_META));
        assert_eq!(quarantined(&result, BOSS_META), "importer");
        allow_all();
        lease.release().await.unwrap();
    });
}

#[test]
fn the_editors_per_user_state_is_engine_state_neither_copied_nor_committed_by_default() {
    const STATE: &str = "UserSettings/Search.settings";
    let shop = Shop::with_repo();
    shop.put(STATE, "project editor state");
    run(async move {
        let manager = default_excludes(&shop);
        let lease = manager.acquire_lease(request("t")).await.unwrap();
        write(&lease.path(), STATE, "lease editor state");
        write(&lease.path(), "Assets/Scripts/Real.cs", "class Real {}");
        let result = publish(&lease).await;
        assert!(holds(&result.written, "Assets/Scripts/Real.cs"));
        assert_eq!(result.conflicts, Vec::<String>::new());
        assert!(!holds(&result.written, STATE));
        assert_eq!(shop.read(STATE), "project editor state");
        assert!(DEFAULT_WORKSPACE_COPY_EXCLUDES.contains(&"UserSettings"));
    });
}

#[test]
fn withdraws_a_new_asset_whose_meta_could_not_follow_so_the_pair_never_lands_half() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        write(&lease.path(), BOSS, "pixels");
        let meta = write(&lease.path(), BOSS_META, "importer");
        make_unreadable(&meta);
        let result = lease.commit().await.unwrap().slashed();
        assert!(!there(&shop.at(BOSS)));
        assert!(!there(&shop.at(BOSS_META)));
        assert_eq!(result.written, Vec::<String>::new());
        assert!(starts(&result.failed, &format!("{BOSS} (withdrawn")));
        assert!(starts(&result.failed, &format!("{BOSS_META} (")));
        assert_eq!(quarantined(&result, BOSS), "pixels");
        allow_all();
        lease.release().await.unwrap();
    });
}

/// A project with a pair, and a lease in which the worker rewrote both halves.
async fn rewritten_pair(shop: &Shop) -> std::rc::Rc<dyn WorkspaceLease> {
    shop.put(HERO, "old pixels");
    shop.put(HERO_META, "old importer");
    let lease = shop.copy().await;
    write(&lease.path(), HERO, "new pixels");
    write(&lease.path(), HERO_META, "new importer");
    lease
}

fn told_of_hero(failed: &[String]) -> &str {
    let start = format!("{HERO} (");
    failed.iter().find(|f| f.starts_with(&start)).unwrap()
}

#[test]
fn a_pair_is_not_published_when_the_projects_copy_could_not_be_backed_up() {
    let shop = Shop::new();
    run(async move {
        let lease = rewritten_pair(&shop).await;
        refuse(|call, _, to| (call == "copyfile" && to.ends_with(".prev")).then_some(EACCES));
        let result = lease.commit().await.unwrap().slashed();
        assert_eq!(shop.read(HERO), "old pixels");
        assert_eq!(shop.read(HERO_META), "old importer");
        assert_eq!(result.written, Vec::<String>::new());
        told_of_hero(&result.failed);
        assert_eq!(quarantined(&result, HERO), "new pixels");
        allow_all();
        lease.release().await.unwrap();
    });
}

/// The `.meta` cannot be written, and putting the asset back fails too.
fn meta_and_rollback_refused(call: &str, from: &str, to: &str) -> bool {
    call == "rename" && (to.ends_with("Hero.png.meta") || from.ends_with(".restore"))
}

#[test]
fn a_rollback_that_could_not_be_applied_keeps_the_projects_previous_version() {
    let shop = Shop::new();
    run(async move {
        let lease = rewritten_pair(&shop).await;
        refuse(|call, from, to| meta_and_rollback_refused(call, from, to).then_some(EACCES));
        let result = lease.commit().await.unwrap().slashed();
        let told = told_of_hero(&result.failed);
        assert!(told.contains("previous version is kept at"), "{told}");
        assert_eq!(
            quarantined(&result, &format!("previous/{HERO}")),
            "old pixels"
        );
        assert!(!there(&shop.at(".strada/lease-staging")));
        allow_all();
        lease.release().await.unwrap();
    });
}

#[test]
fn keeps_the_staged_copy_when_a_rollback_can_be_neither_applied_nor_preserved() {
    let shop = Shop::new();
    run(async move {
        let lease = rewritten_pair(&shop).await;
        refuse(|call, from, to| {
            let recovery = to.contains("lease-conflicts") && to.contains("previous");
            if call == "copyfile" && recovery {
                return Some(ENOSPC);
            }
            meta_and_rollback_refused(call, from, to).then_some(EACCES)
        });
        let result = lease.commit().await.unwrap().slashed();
        let told = told_of_hero(&result.failed);
        assert!(told.contains("staged copy under"), "{told}");
        let list = |dir: &str| -> Vec<String> {
            let entries = std::fs::read_dir(dir).unwrap();
            let path = |e: std::fs::DirEntry| e.path().to_string_lossy().into_owned();
            entries.map(|e| path(e.unwrap())).collect()
        };
        let staged = list(&shop.at(".strada/lease-staging"));
        let kept: Vec<String> = staged
            .iter()
            .flat_map(|dir| list(dir))
            .map(|file| text(&file))
            .collect();
        assert!(holds(&kept, "old pixels"), "{kept:?}");
        allow_all();
        lease.release().await.unwrap();
    });
}

#[test]
fn rolls_an_overwritten_asset_back_when_its_meta_cannot_follow() {
    let shop = Shop::new();
    run(async move {
        let lease = rewritten_pair(&shop).await;
        refuse(|call, _, to| (call == "rename" && to.ends_with("Hero.png.meta")).then_some(EACCES));
        let result = lease.commit().await.unwrap().slashed();
        assert_eq!(shop.read(HERO), "old pixels");
        assert_eq!(shop.read(HERO_META), "old importer");
        assert!(result.failed.iter().any(|f| f.contains("rolled back")));
        assert_eq!(quarantined(&result, HERO), "new pixels");
        assert!(!there(&shop.at(".strada/lease-staging")));
        allow_all();
        lease.release().await.unwrap();
    });
}

#[test]
fn only_an_already_gone_file_counts_as_a_withdrawal() {
    assert!(is_already_gone(Some("ENOENT")));
    assert!(!is_already_gone(Some("EBUSY")));
    assert!(!is_already_gone(Some("EPERM")));
    assert!(!is_already_gone(None));
}

// reason: a folder without its write bit keeps the ledger from being removed.
#[cfg(unix)]
#[test]
fn a_commit_whose_ledger_cannot_be_removed_still_succeeds() {
    const FINE: &str = "Assets/Scripts/Fine.cs";
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        write(&lease.path(), FINE, "ok");
        // The ledger lives beside the lease: it cannot be written or removed now.
        chmod(&shop.lease_root, 0o555);
        let result = lease.commit().await;
        chmod(&shop.lease_root, 0o755);
        assert!(holds(&result.unwrap().written, FINE));
        assert_eq!(shop.read(FINE), "ok");
        lease.release().await.unwrap();
    });
}

#[test]
fn replay_never_lands_a_file_under_an_unreadable_directory_the_walk_could_not_copy_home() {
    const LOCKED: &str = "Assets/Locked/New.cs";
    let shop = Shop::with_repo();
    run(async move {
        let lease = shop.worktree().await;
        write(&lease.path(), LOCKED, "class New {}");
        worker_commit(&lease.path(), "locked work");
        make_unreadable(&format!("{}/Assets/Locked", lease.path()));
        let result = lease.commit().await.unwrap().slashed();
        assert!(starts(&result.failed, "Assets/Locked (unreadable"));
        let tree = shop.git(&["ls-tree", "-r", "--name-only", "HEAD"]);
        assert!(!tree.contains(LOCKED), "{tree}");
        assert!(!there(&shop.at(LOCKED)));
        allow_all();
        lease.release().await.unwrap();
    });
}

#[test]
fn replay_never_lands_an_excluded_top_level_directory_the_copy_back_skipped() {
    const REAL: &str = "Assets/Scripts/Real.cs";
    let shop = Shop::with_repo();
    run(async move {
        let manager = default_excludes(&shop);
        let lease = manager.acquire_lease(request("t")).await.unwrap();
        write(
            &lease.path(),
            "UserSettings/Search.settings",
            "editor state",
        );
        write(&lease.path(), REAL, "class Real {}");
        git(&lease.path(), &["add", "-A", "-f"]);
        git(&lease.path(), &["commit", "-qm", "with editor state"]);
        let result = publish(&lease).await;
        assert!(holds(&result.written, REAL));
        let tree = shop.git(&["ls-tree", "-r", "--name-only", "HEAD"]);
        assert!(tree.contains(REAL), "{tree}");
        assert!(!tree.contains("UserSettings/Search.settings"), "{tree}");
    });
}

#[test]
fn leaves_no_quarantine_behind_when_there_are_no_conflicts() {
    let shop = Shop::new();
    run(async move {
        let lease = shop.copy().await;
        write(&lease.path(), ROUTE, "fresh");
        let result = publish(&lease).await;
        assert_eq!(result.conflicts, Vec::<String>::new());
        assert_eq!(result.conflicts_quarantined_under, None);
        assert!(!there(&shop.at(".strada/lease-conflicts")));
    });
}

#[test]
fn retires_the_oldest_recordings_entries_after_the_copy_back_and_reports_it() {
    let shop = Shop::new();
    // One time for all of them, so that the name decides.
    let two_days_ago = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs() - 48 * 60 * 60;
    for i in 0..30 {
        let dir = format!("Recordings/old_{i:02}");
        shop.put(&format!("{dir}/frame_0.png"), "x");
        // Entries an earlier lease wrote.
        shop.put(&format!("{dir}/.strada-capture"), "lease");
        stamp(&shop.at(&dir), two_days_ago);
    }
    run(async move {
        let lease = shop.copy().await;
        write(&lease.path(), "Recordings/this_run/frame_0.png", "new");
        let result = publish(&lease).await;
        assert_eq!(result.captures_pruned.unwrap().removed, 6.0);
        assert!(there(&shop.at("Recordings/this_run/frame_0.png")));
        assert!(!there(&shop.at("Recordings/old_29")));
    });
}

#[test]
fn does_not_carry_publish_or_conflict_on_bin_obj_build_output() {
    const CACHE: &str = "Sim/RouteSim/obj/Debug/RouteSim.cache";
    const LIBRARY: &str = "Sim/RouteSim/bin/Debug/RouteSim.dll";
    let shop = Shop::new();
    shop.put(CACHE, "project build");
    shop.put(LIBRARY, "project build");
    shop.put("bin/tools.sh", "#!/bin/sh\necho hi\n");
    run(async move {
        let lease = shop.copy().await;
        write(&lease.path(), CACHE, "lease build");
        write(&lease.path(), LIBRARY, "lease build");
        write(&lease.path(), "Assets/Scripts/Real.cs", "the actual work");
        write(&lease.path(), "bin/tools.sh", "#!/bin/sh\necho edited\n");
        let result = publish(&lease).await;
        assert_eq!(result.conflicts, Vec::<String>::new());
        assert!(holds(&result.written, "Assets/Scripts/Real.cs"));
        assert_eq!(shop.read(CACHE), "project build");
        assert_eq!(shop.read(LIBRARY), "project build");
        assert_eq!(shop.read("bin/tools.sh"), "#!/bin/sh\necho edited\n");
    });
}

#[test]
fn reports_the_commit_as_unfinished_when_another_writer_holds_the_project_lock() {
    let shop = Shop::new();
    run(async move {
        let manager = WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
            project_lock_timeout_ms: Some(50.0),
            ..shop.plain_options()
        })
        .unwrap();
        let lease = manager.acquire_lease(temp_copy_request("t")).await.unwrap();
        write(&lease.path(), EXISTING, "the worker's work");
        // A live holder: this very process.
        let host = std::process::Command::new("hostname").output().unwrap();
        let host = String::from_utf8(host.stdout).unwrap().trim().to_owned();
        let mut owner = Object::new();
        owner.insert("pid", f64::from(std::process::id()));
        owner.insert("host", host.as_str());
        owner.insert("token", "someone-else");
        owner.insert("at", "2026-01-01T00:00:00.000Z");
        shop.put(".strada/locks/project-write.lock/owner", "");
        write_record(&shop.at(".strada/locks/project-write.lock/owner"), owner);

        let result = lease.commit().await.unwrap().slashed();

        assert_eq!(result.written, Vec::<String>::new());
        let failed = result.failed.join(" ");
        let why = "project write lock could not be taken";
        assert!(failed.contains(why), "{failed}");
        assert_eq!(shop.read(EXISTING), "original");
        let in_lease = text(&format!("{}/{EXISTING}", lease.path()));
        assert_eq!(in_lease, "the worker's work");
        std::fs::remove_dir_all(shop.at(".strada/locks/project-write.lock")).unwrap();
        lease.release().await.unwrap();
    });
}
