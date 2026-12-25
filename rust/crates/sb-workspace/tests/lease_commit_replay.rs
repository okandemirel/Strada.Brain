//! `workspace-lease-commit.test.ts`, the deletions a commit applies and the commits it replays
//! onto the project's HEAD. Real repositories.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/shop.rs"]
mod shop;
#[path = "common/lease_b.rs"]
mod support;

use shop::*;

const ROUTE: &str = "Assets/Scripts/Route.cs";
const SCENE: &str = "Assets/InitTestScene0e93b2d6.unity";
const SCENE_META: &str = "Assets/InitTestScene0e93b2d6.unity.meta";
const SPAWNER: &str = "Assets/Scripts/CampSpawner.cs";

/// What each entry of `deleted` names, before its reason, in order of name.
fn names(deleted: &[String]) -> Vec<&str> {
    let mut names: Vec<&str> = deleted
        .iter()
        .map(|d| d.split(" — ").next().unwrap())
        .collect();
    names.sort_unstable();
    names
}

fn with_scene() -> Shop {
    let shop = Shop::new();
    shop.put(SCENE, "scene");
    shop.put(SCENE_META, "meta");
    shop.commit_all("campaign: Sprint 1 — project setup");
    shop
}

#[test]
fn does_not_delete_a_file_someone_changed_while_the_worker_ran_nor_split_its_pair() {
    let shop = with_scene();
    run(async move {
        let lease = shop.worktree().await;
        rm(&format!("{}/{SCENE}", lease.path()));
        rm(&format!("{}/{SCENE_META}", lease.path()));
        shop.put(SCENE, "NEW SCENE WORK, much longer than before");
        let result = publish(&lease).await;
        assert!(shop.read(SCENE).contains("NEW SCENE WORK"));
        assert!(there(&shop.at(SCENE_META)));
        assert_eq!(result.deleted, Vec::<String>::new());
        assert!(holds(&result.removed, SCENE));
        assert!(holds(&result.removed, SCENE_META));
    });
}

#[test]
fn deletes_an_asset_and_its_meta_together() {
    let shop = with_scene();
    run(async move {
        let lease = shop.worktree().await;
        rm(&format!("{}/{SCENE}", lease.path()));
        rm(&format!("{}/{SCENE_META}", lease.path()));
        let result = publish(&lease).await;
        assert!(!there(&shop.at(SCENE)));
        assert!(!there(&shop.at(SCENE_META)));
        assert_eq!(names(&result.deleted), [SCENE, SCENE_META]);
        assert_eq!(result.removed, Vec::<String>::new());
    });
}

#[test]
fn removes_a_scaffolding_scene_and_a_campaign_authored_duplicate_keeps_a_user_file() {
    const NOTES: &str = "Assets/Scripts/UserNotes.cs";
    let shop = Shop::new();
    shop.put(SCENE, "scene");
    shop.put(SPAWNER, "dup");
    shop.put(NOTES, "mine");
    shop.commit_all("campaign: Sprint 1 — project setup");
    shop.put(NOTES, "minemore\n");
    shop.commit_all("my own tweak");
    run(async move {
        let lease = shop.worktree().await;
        for rel in [SCENE, SPAWNER, NOTES] {
            rm(&format!("{}/{rel}", lease.path()));
        }
        let result = publish(&lease).await;
        let deleted = names(&result.deleted);
        assert!(deleted.contains(&SCENE) && deleted.contains(&SPAWNER));
        let told = result.deleted.join("\n");
        assert!(told.contains("scaffolding scene"), "{told}");
        assert!(
            told.contains("every commit that touched it was the system's own"),
            "{told}"
        );
        assert_eq!(result.removed, [NOTES]);
        assert!(!there(&shop.at(SCENE)));
        assert!(!there(&shop.at(SPAWNER)));
        assert!(there(&shop.at(NOTES)));
    });
}

#[test]
fn applies_the_deletion_even_when_the_history_is_not_campaign_only() {
    const SOLO: &str = "Assets/Scripts/Solo.cs";
    let shop = Shop::new();
    shop.put(SPAWNER, "module copy");
    let twin = "Assets/Modules/TradeModule/Scripts/CampSpawner.cs";
    shop.put(twin, "module copy");
    shop.put(SOLO, "no twin");
    shop.commit_all("feat: add the camp spawner");
    run(async move {
        let lease = shop.worktree().await;
        rm(&format!("{}/{SPAWNER}", lease.path()));
        rm(&format!("{}/{SOLO}", lease.path()));
        let result = publish(&lease).await;
        let told = result.deleted.join("\n");
        let why = format!("CampSpawner.cs — loose duplicate of {twin}");
        assert!(told.contains(&why), "{told}");
        assert!(!there(&shop.at(SPAWNER)));
        assert_eq!(result.removed, [SOLO]);
    });
}

#[test]
fn does_not_replay_a_version_the_worker_took_back() {
    let shop = Shop::with_repo();
    run(async move {
        let lease = shop.worktree().await;
        write(&lease.path(), ROUTE, "version B");
        worker_commit(&lease.path(), "feat: route B");
        write(&lease.path(), ROUTE, "version A");
        let result = publish(&lease).await;
        // Whatever the commit says, it may not claim B.
        let head = shop.git(&["show", "--name-only", "--format=", "HEAD"]);
        if head.contains("Route.cs") {
            let shown = shop.git(&["show", &format!("HEAD:{ROUTE}")]);
            assert_eq!(shown, "version A");
        }
        assert_eq!(shop.read(ROUTE), "version A");
        assert!(replayed(&result).unwrap_or(0.0) <= 1.0);
    });
}

#[test]
fn a_series_that_ends_at_withdrawn_content_is_held_whole_not_just_at_its_last_commit() {
    let shop = Shop::with_repo();
    run(async move {
        let lease = shop.worktree().await;
        write(&lease.path(), EXISTING, "version B");
        worker_commit(&lease.path(), "feat: route B");
        write(&lease.path(), EXISTING, "version C");
        worker_commit(&lease.path(), "feat: route C");
        write(&lease.path(), EXISTING, "original");
        let result = publish(&lease).await;
        assert_eq!(shop.read(EXISTING), "original");
        for sha in shop.git(&["log", "--format=%H"]).lines() {
            let shown = git_raw(&shop.source, &["show", &format!("{sha}:{EXISTING}")]);
            assert_eq!(shown, "original");
        }
        assert_eq!(replayed(&result).unwrap_or(0.0), 0.0);
    });
}

/// The person stages a version of their own and puts the file back; the worker commits another.
fn stage_and_edit(shop: &Shop, lease: &str) {
    shop.put(EXISTING, "the person's staged version");
    shop.git(&["add", EXISTING]);
    shop.put(EXISTING, "original");
    write(lease, EXISTING, "the worker's version");
    worker_commit(lease, "feat: worker edit");
}

#[test]
fn a_persons_staged_version_survives_the_replay() {
    let shop = Shop::with_repo();
    run(async move {
        let lease = shop.worktree().await;
        stage_and_edit(&shop, &lease.path());
        publish(&lease).await;
        let staged = shop.git(&["show", &format!(":{EXISTING}")]);
        assert_eq!(staged, "the person's staged version");
    });
}

#[test]
fn a_commit_whose_metadata_cannot_be_read_is_a_hole_in_the_series() {
    let shop = Shop::with_repo();
    let before = shop.head();
    run(async move {
        // The second commit's metadata read fails.
        let runner = failing(|args| has(args, "show") && has(args, "-s"), 2);
        let lease = shop.worktree_running(Some(runner)).await;
        write(&lease.path(), "Assets/Scripts/One.cs", "1");
        worker_commit(&lease.path(), "feat: one");
        write(&lease.path(), "Assets/Scripts/Two.cs", "2");
        worker_commit(&lease.path(), "feat: two");
        let result = publish(&lease).await;
        assert_eq!(shop.head(), before);
        assert_eq!(replayed(&result), Some(0.0));
    });
}

#[test]
fn a_failed_git_inspection_aborts_the_chain_too_not_just_a_failed_stage() {
    let shop = Shop::with_repo();
    let before = shop.head();
    run(async move {
        let runner = failing(|args| has(args, "write-tree"), 2);
        let lease = shop.worktree_running(Some(runner)).await;
        write(&lease.path(), ROUTE, "v1");
        worker_commit(&lease.path(), "feat: route v1");
        write(&lease.path(), "Assets/Scripts/Other.cs", "v2");
        worker_commit(&lease.path(), "feat: other");
        let result = publish(&lease).await;
        assert_eq!(shop.head(), before);
        assert_eq!(replayed(&result), Some(0.0));
    });
}

#[test]
fn an_index_it_could_not_read_is_an_index_it_does_not_touch() {
    let shop = Shop::with_repo();
    run(async move {
        let runner = failing(|args| has(args, "diff") && has(args, "--cached"), 0);
        let lease = shop.worktree_running(Some(runner)).await;
        stage_and_edit(&shop, &lease.path());
        publish(&lease).await;
        let staged = shop.git(&["show", &format!(":{EXISTING}")]);
        assert_eq!(staged, "the person's staged version");
    });
}

#[test]
fn a_series_that_cannot_be_built_whole_leaves_the_branch_where_it_was() {
    let shop = Shop::with_repo();
    let before = shop.head();
    run(async move {
        // The second commit of the series cannot be staged.
        let runner = failing(|args| has(args, "read-tree"), 2);
        let lease = shop.worktree_running(Some(runner)).await;
        write(&lease.path(), ROUTE, "v1");
        worker_commit(&lease.path(), "feat: route v1");
        write(&lease.path(), ROUTE, "v2");
        worker_commit(&lease.path(), "feat: route v2");
        let result = publish(&lease).await;
        assert_eq!(shop.head(), before);
        assert_eq!(replayed(&result), Some(0.0));
        assert_eq!(shop.read(ROUTE), "v2");
    });
}

#[test]
fn a_path_whose_current_content_cannot_be_read_is_held_not_replayed() {
    const EXTRA: &str = "Assets/Scripts/Extra.cs";
    let shop = Shop::with_repo();
    run(async move {
        let lease = shop.worktree().await;
        let extra = write(&lease.path(), EXTRA, "scaffolding");
        worker_commit(&lease.path(), "feat: scaffolding");
        rm(&extra);
        let result = publish(&lease).await;
        assert!(!there(&shop.at(EXTRA)));
        let head = shop.git(&["show", "--name-only", "--format=", "HEAD"]);
        assert!(!head.contains("Extra.cs"), "{head}");
        assert_eq!(replayed(&result).unwrap_or(0.0), 0.0);
    });
}

#[test]
fn a_path_with_a_comma_in_its_name_is_carried_whole() {
    const IDLE: &str = "Assets/Scripts/Hero,Idle.cs";
    let shop = Shop::with_repo();
    run(async move {
        let lease = shop.worktree().await;
        write(&lease.path(), IDLE, "frames");
        worker_commit(&lease.path(), "feat: idle");
        let result = publish(&lease).await;
        assert_eq!(replayed(&result), Some(1.0));
        let head = shop.git(&["show", "--name-only", "--format=", "HEAD"]);
        assert!(head.contains(IDLE), "{head}");
        assert_eq!(shop.read(IDLE), "frames");
        // The path reads as committed, not as a staged reversal.
        assert_eq!(shop.git(&["status", "--porcelain", "--", IDLE]), "");
    });
}

#[test]
fn replays_the_agents_commits_onto_the_projects_head_in_order_with_author_message_and_content() {
    let shop = Shop::with_repo();
    shop.put("Assets/Scripts/Wip.cs", "user wip");
    let before = shop.head();
    run(async move {
        let lease = shop.worktree().await;
        assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);
        write(&lease.path(), ROUTE, "v1");
        worker_commit(&lease.path(), "feat: route v1");
        write(&lease.path(), ROUTE, "v2");
        write(&lease.path(), EXISTING, "edited");
        worker_commit(&lease.path(), "feat: route v2");
        let result = publish(&lease).await;

        let told = result.commits_replayed.unwrap();
        assert_eq!((told.replayed, told.skipped), (2.0, 0.0));
        assert!(told.submodules.is_none());
        let subjects = shop.git(&["log", "--format=%s", "-n", "3"]);
        assert_eq!(subjects, "feat: route v2\nfeat: route v1\ninit");
        assert_eq!(shop.git(&["log", "--format=%an", "-n", "1"]), "worker");
        let message = shop.git(&["log", "--format=%B", "-n", "1"]);
        assert!(message.contains("Strada-Lease-Commit:"), "{message}");
        let range = format!("{before}..HEAD~1");
        let first = shop.git(&["show", &range, "--format=", "--name-only"]);
        assert_eq!(first, ROUTE);
        assert_eq!(shop.git(&["show", &format!("HEAD~1:{ROUTE}")]), "v1");
        assert_eq!(shop.git(&["show", &format!("HEAD:{ROUTE}")]), "v2");
        assert_eq!(shop.read(ROUTE), "v2");
        // The person's own work is still theirs, uncommitted.
        let status = shop.git(&["status", "--porcelain", "--", "Assets"]);
        assert_eq!(status, "?? Assets/Scripts/Wip.cs");
        assert_eq!(shop.git(&["branch", "--list", "lease-salvage/*"]), "");
    });
}

#[test]
fn does_not_commit_a_conflicted_path_and_salvages_the_stranded_commit_on_a_branch() {
    let shop = Shop::with_repo();
    run(async move {
        let lease = shop.worktree().await;
        write(&lease.path(), EXISTING, "agent");
        worker_commit(&lease.path(), "feat: existing");
        let stranded = git(&lease.path(), &["rev-parse", "HEAD"]);
        shop.put(EXISTING, "user");
        touch(&shop.at(EXISTING), 5000);
        let result = publish(&lease).await;

        assert!(holds(&result.conflicts, EXISTING));
        let told = result.commits_replayed.unwrap();
        assert_eq!((told.replayed, told.skipped), (0.0, 1.0));
        assert_eq!(told.shas, Vec::<String>::new());
        assert!(told.submodules.is_none());
        assert_eq!(shop.git(&["log", "--format=%s", "-n", "2"]), "init");
        assert_eq!(shop.read(EXISTING), "user");
        let holding = [
            "branch",
            "--contains",
            &stranded,
            "--list",
            "lease-salvage/*",
        ];
        assert!(shop.git(&holding).contains("lease-salvage/"));
    });
}

#[test]
fn leaves_the_users_staged_changes_staged_and_uncommitted() {
    let shop = Shop::with_repo();
    shop.put("Assets/Scripts/Staged.cs", "staged by user");
    shop.git(&["add", "Assets/Scripts/Staged.cs"]);
    run(async move {
        let lease = shop.worktree().await;
        write(&lease.path(), ROUTE, "v1");
        worker_commit(&lease.path(), "feat: route");
        publish(&lease).await;
        assert_eq!(shop.git(&["log", "--format=%s", "-n", "1"]), "feat: route");
        let head = shop.git(&["show", "HEAD", "--format=", "--name-only"]);
        assert_eq!(head, ROUTE);
        let status = shop.git(&["status", "--porcelain", "--", "Assets"]);
        assert_eq!(status, "A  Assets/Scripts/Staged.cs");
    });
}

#[test]
fn makes_no_project_commit_when_the_agent_committed_nothing() {
    let shop = Shop::with_repo();
    run(async move {
        let lease = shop.worktree().await;
        write(&lease.path(), ROUTE, "v1");
        let result = publish(&lease).await;
        assert!(result.commits_replayed.is_none());
        assert_eq!(shop.git(&["log", "--format=%s", "-n", "2"]), "init");
        assert_eq!(shop.git(&["branch", "--list", "lease-salvage/*"]), "");
    });
}
