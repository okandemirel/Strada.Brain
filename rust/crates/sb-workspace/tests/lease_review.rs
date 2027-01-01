//! `workspace-lease-review.test.ts`: the lease-lifecycle defects an adversarial review found, each
//! against real git in temporary folders.

#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/lease_b.rs"]
mod support;

use common::Slashed as _;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::{TempDir, run};
use sb_rt::{Task, sleep, start};
use sb_workspace::agents::multi::capture_retention::CAPTURE_MARKER_FILE;
use sb_workspace::agents::multi::system_owned_path::LEASE_WRITTEN_LEDGER;
use sb_workspace::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_workspace::agents::multi::workspace_lease_manager::{
    read_commit_ledger, set_salvage_stand_in,
};
use support::*;

const EXCL: [&str; 5] = ["Library", "Temp", "Logs", "Builds", "obj"];

struct Studio {
    _source: TempDir,
    _lease_root: TempDir,
    source: String,
    lease_root: String,
}

impl Studio {
    fn new() -> Self {
        let (source_dir, lease_dir) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        Studio {
            source: source_dir.path(),
            lease_root: lease_dir.path(),
            _source: source_dir,
            _lease_root: lease_dir,
        }
    }

    fn manager_for(&self, project: &str, worktree: bool) -> WorkspaceLeaseManager {
        WorkspaceLeaseManager::new(WorkspaceLeaseManagerOptions {
            additional_excludes: Some(EXCL.iter().map(|e| (*e).to_owned()).collect()),
            prefer_git_worktree: Some(worktree),
            ..options(project, &self.lease_root)
        })
        .unwrap()
    }

    fn manager(&self) -> WorkspaceLeaseManager {
        self.manager_for(&self.source, false)
    }

    async fn temp_copy(&self) -> Rc<dyn WorkspaceLease> {
        self.manager()
            .acquire_lease(temp_copy_request("t"))
            .await
            .unwrap()
    }

    async fn worktree(&self) -> Rc<dyn WorkspaceLease> {
        self.manager_for(&self.source, true)
            .acquire_lease(request("t"))
            .await
            .unwrap()
    }

    fn put(&self, rel: &str, body: impl AsRef<[u8]>) -> String {
        write(&self.source, rel, body)
    }

    fn path(&self, rel: &str) -> String {
        format!("{}/{rel}", self.source)
    }

    fn read(&self, rel: &str) -> String {
        text(&self.path(rel))
    }

    fn has(&self, rel: &str) -> bool {
        there(&self.path(rel))
    }

    fn repo(&self, message: &str) {
        git(&self.source, &["init", "-q"]);
        git(&self.source, &["config", "user.email", "a@b"]);
        git(&self.source, &["config", "user.name", "t"]);
        git(&self.source, &["config", "commit.gpgsign", "false"]);
        git(&self.source, &["add", "-A"]);
        git(&self.source, &["commit", "-qm", message]);
    }

    /// A lease root entry left by an owner that is not running.
    fn orphan(&self) -> String {
        let id = "3f2b8c1e-7a4d-4e9b-9c6a-1d2e3f4a5b6c";
        let orphan = format!("{}/task-1-{id}", self.lease_root);
        write(&orphan, "Assets/Scripts/HalfWritten.cs", "agent work");
        let mut owner = sb_js::json::Object::new();
        owner.insert("pid", 2_147_483_000.0);
        owner.insert("startedAt", 1.0);
        owner.insert("projectRoot", self.source.as_str());
        write_record(&format!("{orphan}/.strada-lease-owner.json"), owner);
        orphan
    }
}

fn quarantined(result: &WorkspaceCommitResult, rel: &str) -> String {
    let under = result.conflicts_quarantined_under.as_deref().unwrap();
    text(&format!("{under}/{rel}"))
}

// ---- deletions -----------------------------------------------------------------------------------

#[test]
fn a_users_editor_and_tests_scripts_are_not_scaffolding_scenes() {
    run(async {
        let studio = Studio::new();
        studio.put("Assets/Editor/BuildPipeline.cs", "user editor script");
        studio.put("Assets/Tests/PlayerTests.cs", "user test");
        studio.put("Assets/Tests/InitTestScene123.unity", "scaffold");
        let lease = studio.temp_copy().await;
        for rel in [
            "Assets/Editor/BuildPipeline.cs",
            "Assets/Tests/PlayerTests.cs",
            "Assets/Tests/InitTestScene123.unity",
        ] {
            rm(&format!("{}/{rel}", lease.path()));
        }
        let result = publish(&lease).await;
        assert!(studio.has("Assets/Editor/BuildPipeline.cs"));
        assert!(studio.has("Assets/Tests/PlayerTests.cs"));
        assert!(!studio.has("Assets/Tests/InitTestScene123.unity"));
        let mut removed = result.removed.clone();
        removed.sort();
        assert_eq!(
            removed,
            [
                "Assets/Editor/BuildPipeline.cs",
                "Assets/Tests/PlayerTests.cs"
            ]
        );
    });
}

#[test]
fn a_loose_script_that_merely_shares_a_module_files_name_is_not_a_duplicate() {
    run(async {
        let studio = Studio::new();
        studio.put("Assets/Scripts/Utils.cs", "the user's utils");
        studio.put("Assets/Modules/Core/Utils.cs", "unrelated module utils");
        studio.put("Assets/Scripts/Dup.cs", "same bytes");
        studio.put("Assets/Modules/Core/Dup.cs", "same bytes");
        studio.put(LEASE_WRITTEN_LEDGER, "Assets/Scripts/Ledgered.cs\n");
        studio.put("Assets/Scripts/Ledgered.cs", "older lease output");
        studio.put("Assets/Modules/Core/Ledgered.cs", "module version");
        let lease = studio.temp_copy().await;
        for name in ["Utils.cs", "Dup.cs", "Ledgered.cs"] {
            rm(&format!("{}/Assets/Scripts/{name}", lease.path()));
        }
        let result = publish(&lease).await;
        assert!(studio.has("Assets/Scripts/Utils.cs")); // name only: stays
        assert!(!studio.has("Assets/Scripts/Dup.cs")); // byte-identical: goes
        assert!(!studio.has("Assets/Scripts/Ledgered.cs")); // a lease wrote it: goes
        assert!(
            result
                .deleted
                .join("\n")
                .contains("Ledgered.cs \u{2014} loose duplicate")
        );
        // Both applied deletions are recoverable.
        assert_eq!(
            quarantined(&result, "deleted/Assets/Scripts/Ledgered.cs"),
            "older lease output"
        );
        assert_eq!(
            quarantined(&result, "deleted/Assets/Scripts/Dup.cs"),
            "same bytes"
        );
    });
}

#[test]
fn with_no_ledger_yet_a_loose_script_that_merely_shares_a_module_files_name_stays() {
    run(async {
        let studio = Studio::new();
        studio.put("Assets/Scripts/Utils.cs", "the user's utils");
        studio.put("Assets/Modules/Core/Utils.cs", "unrelated module utils");
        studio.put("Assets/Scripts/Dup.cs", "same bytes");
        studio.put("Assets/Modules/Core/Dup.cs", "same bytes");
        assert!(!studio.has(LEASE_WRITTEN_LEDGER));
        let lease = studio.temp_copy().await;
        rm(&format!("{}/Assets/Scripts/Utils.cs", lease.path()));
        rm(&format!("{}/Assets/Scripts/Dup.cs", lease.path()));
        let result = publish(&lease).await;
        assert_eq!(studio.read("Assets/Scripts/Utils.cs"), "the user's utils");
        assert_eq!(result.removed, ["Assets/Scripts/Utils.cs"]);
        assert!(!studio.has("Assets/Scripts/Dup.cs")); // byte-identical: still goes
    });
}

#[test]
fn with_no_ledger_a_twin_whose_history_is_the_users_own_stays() {
    run(async {
        let studio = Studio::new();
        studio.put("Assets/Scripts/Utils.cs", "the user's utils");
        studio.put("Assets/Modules/Core/Utils.cs", "unrelated module utils");
        studio.repo("feat: my own utils");
        let lease = studio.temp_copy().await;
        rm(&format!("{}/Assets/Scripts/Utils.cs", lease.path()));
        let result = publish(&lease).await;
        assert_eq!(studio.read("Assets/Scripts/Utils.cs"), "the user's utils");
        assert!(result.deleted.is_empty());
    });
}

#[test]
fn a_ledger_that_exists_but_cannot_be_read_is_not_a_licence_to_delete() {
    run(async {
        let studio = Studio::new();
        studio.put("Assets/Scripts/Utils.cs", "the user's utils");
        studio.put("Assets/Modules/Core/Utils.cs", "unrelated module utils");
        studio.repo("campaign: Sprint 1 \u{2014} envelope");
        // A folder where the ledger file should be: it exists, the read fails.
        std::fs::create_dir_all(studio.path(LEASE_WRITTEN_LEDGER)).unwrap();
        let lease = studio.temp_copy().await;
        rm(&format!("{}/Assets/Scripts/Utils.cs", lease.path()));
        let result = publish(&lease).await;
        assert_eq!(studio.read("Assets/Scripts/Utils.cs"), "the user's utils");
        assert!(result.deleted.is_empty());
    });
}

#[test]
fn a_users_file_swept_into_a_campaign_commit_is_not_the_systems_without_the_ledgers_word() {
    run(async {
        let studio = Studio::new();
        studio.put(
            "Assets/Scripts/MyLevelDesign.cs",
            "the user's uncommitted design",
        );
        studio.put("Assets/Scripts/Generated.cs", "lease output");
        studio.repo("campaign: Sprint 3 \u{2014} envelope");
        studio.put(LEASE_WRITTEN_LEDGER, "Assets/Scripts/Generated.cs\n");
        let lease = studio.temp_copy().await;
        rm(&format!("{}/Assets/Scripts/MyLevelDesign.cs", lease.path()));
        rm(&format!("{}/Assets/Scripts/Generated.cs", lease.path()));
        let result = publish(&lease).await;
        assert!(studio.has("Assets/Scripts/MyLevelDesign.cs"));
        assert!(!studio.has("Assets/Scripts/Generated.cs"));
        assert_eq!(result.removed, ["Assets/Scripts/MyLevelDesign.cs"]);
    });
}

#[test]
fn the_ledger_records_what_each_commit_wrote() {
    run(async {
        let studio = Studio::new();
        studio.put("Assets/Scripts/Existing.cs", "x");
        let lease = studio.temp_copy().await;
        write(&lease.path(), "Assets/Scripts/New.cs", "agent work");
        publish(&lease).await;
        // The ledger is JSON of the names `relative()` gives: `\\` on Windows, written twice.
        let ledger = studio.read(LEASE_WRITTEN_LEDGER).replace(r"\\", "/");
        assert!(ledger.contains("Assets/Scripts/New.cs"));
    });
}

// ---- writes --------------------------------------------------------------------------------------

fn chmod(file: &str, mode: u32) {
    sb_log::node_fs::set_mode(file, mode).unwrap();
}

#[test]
fn a_file_the_commit_could_not_write_is_quarantined_not_destroyed_with_the_lease() {
    run(async {
        let studio = Studio::new();
        studio.put("Assets/Scripts/Locked.cs", "original");
        let lease = studio.temp_copy().await;
        write(
            &lease.path(),
            "Assets/Scripts/Locked.cs",
            "the agent's version",
        );
        chmod(&studio.path("Assets/Scripts/Locked.cs"), 0o444);
        chmod(&studio.path("Assets/Scripts"), 0o555);
        let result = lease.commit().await;
        chmod(&studio.path("Assets/Scripts"), 0o755);
        chmod(&studio.path("Assets/Scripts/Locked.cs"), 0o644);
        let result = result.unwrap().slashed();
        lease.release().await.unwrap();
        // Locked, or judged changed under us: either way the agent's version is preserved.
        let rel = "Assets/Scripts/Locked.cs";
        let kept: Vec<&str> = result
            .failed
            .iter()
            .map(|f| f.split(' ').next().unwrap())
            .chain(result.conflicts.iter().map(String::as_str))
            .collect();
        assert!(kept.contains(&rel), "{kept:?}");
        assert_eq!(quarantined(&result, rel), "the agent's version");
    });
}

#[test]
fn a_gitignored_user_file_the_worktree_never_held_is_a_conflict_not_a_write() {
    run(async {
        let studio = Studio::new();
        let config = "Assets/StreamingAssets/config.json";
        studio.put("Assets/Scripts/Existing.cs", "x");
        studio.put(".gitignore", "Assets/StreamingAssets/config.json\n");
        studio.repo("init");
        studio.put(config, "{\"oven\":\"USER-SECRET\"}");
        let lease = studio.worktree().await;
        assert_eq!(lease.kind(), WorkspaceLeaseKind::GitWorktree);
        assert!(!there(&format!("{}/{config}", lease.path())));
        write(&lease.path(), config, "{\"levels\":1}");
        let result = publish(&lease).await;
        assert!(studio.read(config).contains("USER-SECRET"));
        assert_eq!(result.conflicts, [config]);
        assert_eq!(quarantined(&result, config), "{\"levels\":1}");
    });
}

#[test]
fn a_file_the_user_deleted_during_the_run_is_not_re_created_by_an_agent_edit() {
    run(async {
        let studio = Studio::new();
        let rel = "Assets/Scripts/Obsolete.cs";
        studio.put(rel, "old");
        let lease = studio.temp_copy().await;
        write(&lease.path(), rel, "agent edit");
        rm(&studio.path(rel));
        let result = publish(&lease).await;
        assert!(!studio.has(rel));
        assert_eq!(result.conflicts, [rel]);
    });
}

#[test]
fn an_asset_and_its_meta_travel_together_or_not_at_all() {
    run(async {
        let studio = Studio::new();
        studio.put("Assets/Art/Hero.png", "PNG-v1");
        studio.put("Assets/Art/Hero.png.meta", "guid: 9\nv1 importer");
        let lease = studio.temp_copy().await;
        write(&lease.path(), "Assets/Art/Hero.png", "PNG-v2");
        write(
            &lease.path(),
            "Assets/Art/Hero.png.meta",
            "guid: 9\nv2 importer",
        );
        // The editor touches the project's .meta while the agent runs.
        studio.put("Assets/Art/Hero.png.meta", "guid: 9\nuser importer");
        let result = publish(&lease).await;
        assert!(result.written.is_empty());
        let mut conflicts = result.conflicts.clone();
        conflicts.sort();
        assert_eq!(
            conflicts,
            ["Assets/Art/Hero.png", "Assets/Art/Hero.png.meta"]
        );
        assert_eq!(studio.read("Assets/Art/Hero.png"), "PNG-v1");
    });
}

#[test]
fn git_stash_inside_a_worktree_lease_does_not_revert_the_users_wip_in_the_project() {
    run(async {
        let studio = Studio::new();
        let player = "Assets/Scripts/Player.cs";
        studio.put(player, "class Player { }");
        studio.repo("init");
        studio.put(player, "class Player { /* WIP */ }");
        let lease = studio.worktree().await;
        assert!(text(&format!("{}/{player}", lease.path())).contains("WIP"));
        git(&lease.path(), &["stash", "-q"]);
        write(&lease.path(), "Assets/Scripts/Other.cs", "agent work");
        let result = publish(&lease).await;
        assert!(studio.read(player).contains("WIP"));
        assert_eq!(result.written, ["Assets/Scripts/Other.cs"]);
    });
}

#[test]
fn an_uncommitted_relative_symlink_stays_relative_inside_the_worktree() {
    run(async {
        let studio = Studio::new();
        studio.put("Packages/Shared/Config.cs", "USER ORIGINAL");
        studio.put("Assets/Scripts/A.cs", "x");
        studio.repo("init");
        std::fs::create_dir_all(studio.path("Packages/Vendored")).unwrap();
        common::link("../Shared", &studio.path("Packages/Vendored/Shared"));
        let lease = studio.worktree().await;
        let link = format!("{}/Packages/Vendored/Shared", lease.path());
        assert_eq!(
            std::fs::read_link(link).unwrap().to_str(),
            // libuv writes a link's target with `\\` on Windows.
            Some(common::native("../Shared").as_str())
        );
        lease.release().await.unwrap();
    });
}

// ---- a moved mtime -------------------------------------------------------------------------------

#[test]
fn writes_an_agent_edit_over_a_file_whose_mtime_moved_but_whose_bytes_still_equal_the_seed_head() {
    run(async {
        let studio = Studio::new();
        let scene = "Assets/Scenes/Workbench.unity";
        studio.put(
            scene,
            "%YAML 1.1\n--- !u!1 &1\nGameObject:\n  m_Name: Root\n",
        );
        studio.repo("base");
        let lease = studio.temp_copy().await;
        write(
            &lease.path(),
            scene,
            "%YAML 1.1\n--- !u!1 &1\nGameObject:\n  m_Name: Root\n--- !u!1001 &1001\nPrefabInstance:\n",
        );
        // Something rewrote the project's copy with the same bytes (a merge, a reimport).
        touch(&studio.path(scene), 60_000);
        let result = publish(&lease).await;
        assert!(result.conflicts.is_empty());
        assert_eq!(result.written, [scene]);
        assert!(studio.read(scene).contains("PrefabInstance"));
    });
}

#[test]
fn still_refuses_when_the_bytes_differ_from_the_seed_time_head() {
    run(async {
        let studio = Studio::new();
        let player = "Assets/Scripts/Player.cs";
        studio.put(player, "class Player { }");
        studio.repo("base");
        let lease = studio.temp_copy().await;
        write(&lease.path(), player, "class Player { /* agent */ }");
        studio.put(player, "class Player { /* user */ }");
        touch(&studio.path(player), 60_000);
        let result = publish(&lease).await;
        assert_eq!(result.conflicts, [player]);
        assert!(studio.read(player).contains("/* user */"));
    });
}

#[test]
fn a_crlf_checkout_of_the_seed_time_head_is_not_a_user_edit() {
    run(async {
        let studio = Studio::new();
        let route = "Assets/Scripts/Route.cs";
        studio.put(route, "class Route\n{\n}\n");
        git(&studio.source, &["init", "-q"]);
        git(&studio.source, &["config", "user.email", "a@b"]);
        git(&studio.source, &["config", "user.name", "t"]);
        git(&studio.source, &["config", "commit.gpgsign", "false"]);
        git(&studio.source, &["config", "core.autocrlf", "true"]);
        git(&studio.source, &["add", "-A"]);
        git(&studio.source, &["commit", "-qm", "base"]);
        // Checked out again the way Git for Windows does it: CRLF on disk, LF in the commit.
        rm(&studio.path(route));
        git(&studio.source, &["checkout", "--", route]);
        assert_eq!(studio.read(route), "class Route\r\n{\r\n}\r\n");
        assert_eq!(git(&studio.source, &["status", "--porcelain"]), "");
        let lease = studio.temp_copy().await;
        write(
            &lease.path(),
            route,
            "class Route\r\n{\r\n  // agent\r\n}\r\n",
        );
        touch(&studio.path(route), 60_000);
        let result = publish(&lease).await;
        assert!(result.conflicts.is_empty());
        assert_eq!(result.written, [route]);
        assert!(studio.read(route).contains("// agent"));
    });
}

#[test]
fn a_binary_asset_whose_bytes_still_equal_the_seed_time_head_is_not_a_user_edit() {
    run(async {
        let png: [u8; 15] = [
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0xff, 0xfe,
            0x80,
        ];
        let studio = Studio::new();
        let hero = "Assets/Sprites/Hero.png";
        studio.put(hero, png);
        studio.repo("base");
        let lease = studio.temp_copy().await;
        let mut edited = png.to_vec();
        edited.extend([0x01, 0x02]);
        write(&lease.path(), hero, edited);
        touch(&studio.path(hero), 60_000);
        let result = publish(&lease).await;
        assert!(result.conflicts.is_empty());
        assert_eq!(result.written, [hero]);
        assert!(
            std::fs::read(studio.path(hero))
                .unwrap()
                .ends_with(&[0x01, 0x02])
        );
    });
}

// ---- retention and salvage -----------------------------------------------------------------------

#[test]
fn a_no_op_commit_leaves_the_users_recorder_takes_alone() {
    run(async {
        let studio = Studio::new();
        for i in 0..30 {
            let dir = format!("Recordings/take-{i:02}");
            studio.put(&format!("{dir}/frame.png"), "x");
            touch(&studio.path(&dir), -60_000);
        }
        for i in 0..26 {
            let dir = format!("Recordings/lease-{i:02}");
            studio.put(&format!("{dir}/frame.png"), "x");
            studio.put(&format!("{dir}/{CAPTURE_MARKER_FILE}"), "lease");
            touch(&studio.path(&dir), -60_000);
        }
        let lease = studio.temp_copy().await;
        write(&lease.path(), "Recordings/this-run/frame.png", "new");
        let result = publish(&lease).await;
        for i in 0..30 {
            assert!(studio.has(&format!("Recordings/take-{i:02}")));
        }
        assert!(studio.has(&format!("Recordings/this-run/{CAPTURE_MARKER_FILE}")));
        // 26 old and 1 new marked, keep 25.
        let pruned = result.captures_pruned.unwrap();
        assert_eq!((pruned.removed, pruned.unmarked), (2.0, 30.0));
    });
}

/// Puts `gate` where the salvage runs and counts the salvages begun.
fn hold_salvage(gate: &Task<sb_workspace::Result<()>>) -> Rc<Cell<usize>> {
    let calls = Rc::new(Cell::new(0));
    let (count, gate) = (calls.clone(), gate.clone());
    set_salvage_stand_in(Some(Rc::new(move || {
        count.set(count.get() + 1);
        gate.clone()
    })));
    calls
}

type Pending = Rc<RefCell<Option<Rc<dyn WorkspaceLease>>>>;

/// `manager.acquireLease(..).then(..)`, running by itself.
fn acquiring(manager: &WorkspaceLeaseManager, label: &str) -> (Task<()>, Pending) {
    let slot: Pending = Rc::default();
    let filled = slot.clone();
    let running = manager.acquire_lease(temp_copy_request(label));
    let task = start(async move {
        let lease = running.await.unwrap();
        *filled.borrow_mut() = Some(lease);
    });
    (task, slot)
}

#[test]
fn a_second_manager_for_the_same_project_waits_for_the_first_managers_salvage() {
    run(async {
        let studio = Studio::new();
        studio.orphan();
        let gate: Task<sb_workspace::Result<()>> = Task::pending();
        let calls = hold_salvage(&gate);
        let _first = studio.manager();
        let second = studio.manager();
        let (pending, acquired) = acquiring(&second, "t");
        sleep(60.0).await;
        assert!(acquired.borrow().is_none());
        gate.settle(Ok(()));
        pending.await;
        let lease = acquired.borrow_mut().take().unwrap();
        lease.release().await.unwrap();
        assert_eq!(calls.get(), 1);
        set_salvage_stand_in(None);
    });
}

#[test]
fn a_salvage_that_fails_does_not_fail_every_later_acquire_on_the_managers_built_during_it() {
    run(async {
        let studio = Studio::new();
        studio.orphan();
        // The salvage fails while an acquire is waiting on it.
        let gate: Task<sb_workspace::Result<()>> = Task::pending();
        hold_salvage(&gate);
        let first = studio.manager();
        let second = studio.manager();
        let (waiting, acquired) = acquiring(&second, "t");
        sleep(20.0).await;
        gate.settle(Err(sb_workspace::Error::Message(
            "disk full during salvage".to_owned(),
        )));
        waiting.await;
        let lease = acquired.borrow_mut().take().unwrap();
        lease.release().await.unwrap();
        let again = first.acquire_lease(temp_copy_request("t2")).await.unwrap();
        again.release().await.unwrap();
        set_salvage_stand_in(None);
    });
}

#[test]
fn an_orphan_that_died_mid_commit_carries_a_ledger_and_salvage_removes_it() {
    run(async {
        let studio = Studio::new();
        let orphan = studio.orphan();
        let mut ledger = sb_js::json::Object::new();
        ledger.insert("startedAt", 123.0);
        ledger.insert("sourceRoot", studio.source.as_str());
        ledger.insert("planned", vec!["Assets/Scripts/HalfWritten.cs"]);
        write_record(&format!("{orphan}.commit.json"), ledger);
        assert_eq!(
            read_commit_ledger(&orphan).unwrap().planned,
            ["Assets/Scripts/HalfWritten.cs"]
        );
        let _manager = studio.manager();
        for _ in 0..50 {
            if !there(&orphan) {
                break;
            }
            sleep(100.0).await;
        }
        assert!(!there(&orphan));
        // No seed maps: quarantine only, the planned file is kept for review.
        assert!(!there(&format!("{orphan}.commit.json")));
        assert!(read_commit_ledger(&orphan).is_none());
    });
}

#[test]
fn a_commit_that_finishes_leaves_no_ledger_behind() {
    run(async {
        let studio = Studio::new();
        let lease = studio.temp_copy().await;
        write(&lease.path(), "Assets/Scripts/Done.cs", "x");
        lease.commit().await.unwrap().slashed();
        assert!(!there(&format!("{}.commit.json", lease.path())));
        lease.release().await.unwrap();
    });
}

#[test]
fn an_orphan_recorded_for_another_project_is_left_for_that_projects_manager() {
    run(async {
        let studio = Studio::new();
        let other = TempDir::new().unwrap();
        let orphan = studio.orphan();
        let _manager = studio.manager_for(&other.path(), false);
        sleep(300.0).await;
        assert!(there(&orphan));
        assert!(!there(&other.join(".strada")));
    });
}
