//! Counterparts of `src/tasks/task-storage.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use common::TempDir;
use sb_contracts::agents::providers::provider_core_interface::{MessageContent, UserContent};
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::test_verdict::{TaskRunIntegrity, TaskTestVerdict};
use sb_contracts::tasks::types::{
    SupervisorMode, Task, TaskCancelReason, TaskStatus, TaskWorkspacePolicy,
};
use sb_contracts::types::index::ImageSource;
use sb_records::tasks::task_storage::{PruneHistory, Pruned, TaskStorage};
use sb_values::agents::autonomy::terminal_key::{RunIntegrity, RunIntegritySource, TerminalKey};

const DAY: f64 = 86_400_000.0;

/// `Date.now()`.
fn date_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as f64
}

struct Store {
    storage: TaskStorage,
    db: sb_sqlite::Db,
    dir: TempDir,
}

fn open_file(dir: &TempDir, db: &sb_sqlite::Db, file: &str) -> TaskStorage {
    let storage = TaskStorage::new(db.clone(), dir.join(file)).with_strada_home(dir.join("home"));
    storage.initialize().unwrap();
    storage
}

impl Store {
    fn new() -> Self {
        let dir = TempDir::new();
        let db = sb_sqlite::Db::spawn().unwrap();
        let storage = open_file(&dir, &db, "tasks.db");
        Store { storage, db, dir }
    }

    fn save(&self, tasks: &[&Task]) {
        for task in tasks {
            self.storage.save(task).unwrap();
        }
    }

    fn load(&self, id: &str) -> Option<Task> {
        self.storage.load(id).unwrap()
    }

    fn get(&self, id: &str) -> Task {
        self.load(id).unwrap()
    }

    fn latest(&self, root: &str) -> Task {
        self.storage.find_latest_descendant(root).unwrap().unwrap()
    }

    fn verify(&self, id: &str, json: &str) {
        self.storage.set_verification(id, &json.into()).unwrap();
    }

    fn progress(&self, id: &str, message: &str) {
        self.storage.add_progress(id, &message.into()).unwrap();
    }
}

/// `makeTask(status)`.
fn task(status: TaskStatus) -> Task {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let now = date_now();
    Task {
        estimated_cost_usd: None,
        id: format!("task_{:08x}", NEXT.fetch_add(1, Ordering::Relaxed)),
        chat_id: "chat-1".to_owned(),
        channel_type: "cli".to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: "Test task".into(),
        status,
        prompt: "Test prompt".into(),
        result: None,
        verification: None,
        error: None,
        progress: Vec::new(),
        created_at: now,
        updated_at: now,
        cancel_reason: None,
        completed_at: None,
        parent_id: None,
        origin: None,
        trigger_name: None,
        workspace_policy: None,
        supervisor_mode: None,
        goal_tree: None,
        force_shared_planning: None,
        user_content: None,
        attachments: None,
        orchestrator: None,
    }
}

/// `makeTask(status, { parentId, createdAt, updatedAt })`.
fn at(status: TaskStatus, parent: Option<&Task>, time: f64) -> Task {
    Task {
        parent_id: parent.map(|p| p.id.clone()),
        created_at: time,
        updated_at: time,
        ..task(status)
    }
}

fn ids(tasks: Vec<Task>) -> Vec<String> {
    tasks.into_iter().map(|t| t.id).collect()
}

fn messages(task: &Task) -> Vec<String> {
    task.progress
        .iter()
        .map(|p| p.message.to_string_lossy())
        .collect()
}

#[test]
fn walks_retry_lineages_latest_descendant_containment_stable_root() {
    let s = Store::new();
    let root = at(TaskStatus::Failed, None, 1000.0);
    let retry1 = at(TaskStatus::Failed, Some(&root), 2000.0);
    let retry2 = at(TaskStatus::Executing, Some(&retry1), 3000.0);
    let unrelated = at(TaskStatus::Executing, None, 4000.0);
    s.save(&[&root, &retry1, &retry2, &unrelated]);

    assert_eq!(s.latest(&root.id).id, retry2.id);
    assert_eq!(s.latest(&unrelated.id).id, unrelated.id);

    let contains = |a: &Task, b: &Task| s.storage.lineage_contains(&a.id, &b.id).unwrap();
    assert!(contains(&root, &retry2));
    assert!(contains(&root, &root));
    assert!(!contains(&root, &unrelated));
    assert!(!contains(&retry1, &root));

    let root_of = |t: &Task| s.storage.find_lineage_root_id(&t.id).unwrap();
    assert_eq!(root_of(&retry2), Some(root.id.clone()));
    assert_eq!(root_of(&root), Some(root.id.clone()));
}

#[test]
fn persists_workspace_policy_and_supervisor_mode() {
    let s = Store::new();
    let direct = Task {
        workspace_policy: TaskWorkspacePolicy::parse("none"),
        ..task(TaskStatus::Failed)
    };
    assert!(direct.workspace_policy.is_some());
    let leased = task(TaskStatus::Failed);
    s.save(&[&direct, &leased]);

    assert_eq!(s.get(&direct.id).workspace_policy, direct.workspace_policy);
    assert_eq!(s.get(&leased.id).workspace_policy, None);

    let single = Task {
        supervisor_mode: Some(SupervisorMode::Off),
        ..task(TaskStatus::Failed)
    };
    s.save(&[&single]);
    assert_eq!(s.get(&single.id).supervisor_mode, Some(SupervisorMode::Off));
    assert_eq!(s.get(&leased.id).supervisor_mode, None);
}

#[test]
fn persists_the_campaign_a_task_serves() {
    let s = Store::new();
    let campaign = Task {
        campaign_id: Some("camp_42".to_owned()),
        ..task(TaskStatus::Executing)
    };
    s.save(&[&campaign]);
    assert_eq!(s.get(&campaign.id).campaign_id.as_deref(), Some("camp_42"));
    let solo = task(TaskStatus::Executing);
    s.save(&[&solo]);
    assert_eq!(s.get(&solo.id).campaign_id, None);
}

#[test]
fn a_stored_test_verdict_comes_back_whole_through_load_and_find_latest_descendant() {
    let s = Store::new();
    let root = at(TaskStatus::Failed, None, 1000.0);
    let retry = at(TaskStatus::Completed, Some(&root), 2000.0);
    s.save(&[&root, &retry]);
    let blind = "Unity account link expired or was revoked — re-run the Unity Link step";
    let detail = "PlayMode verification FAILED: 4 of 114 tests failed (unfiltered — the whole PlayMode suite).";
    let verdict = TaskTestVerdict {
        tests_green: Some(false),
        detail: detail.into(),
        unfiltered: Some(true),
        failed_tests: Some(vec![
            "Game.Tests.Ferry_WaitsForTide".to_owned(),
            "Game.Tests.Kiln_VentsOnOverheat".to_owned(),
        ]),
        failed_tests_omitted: Some(2.0),
        asset_sourcing_blind: Some(blind.into()),
        run_integrity: None,
    };
    s.verify(
        &retry.id,
        &format!(
            r#"{{"testsGreen":false,"detail":"{detail}","unfiltered":true,"failedTests":["Game.Tests.Ferry_WaitsForTide","Game.Tests.Kiln_VentsOnOverheat"],"failedTestsOmitted":2,"assetSourcingBlind":"{blind}"}}"#
        ),
    );

    assert_eq!(s.get(&retry.id).verification, Some(verdict.clone()));
    assert_eq!(s.latest(&root.id).verification, Some(verdict));

    s.verify(
        &root.id,
        &format!(r#"{{"detail":"no test run observed","assetSourcingBlind":"{blind}"}}"#),
    );
    assert_eq!(
        s.get(&root.id).verification,
        Some(TaskTestVerdict {
            detail: "no test run observed".into(),
            asset_sourcing_blind: Some(blind.into()),
            ..TaskTestVerdict::default()
        })
    );

    s.verify(
        &root.id,
        r#"{"testsGreen":"yes","detail":7,"unfiltered":"true","failedTests":["Game.Tests.A",3,null],"failedTestsOmitted":"2","assetSourcingBlind":1}"#,
    );
    assert_eq!(
        s.get(&root.id).verification,
        Some(TaskTestVerdict {
            detail: "".into(),
            failed_tests: Some(vec!["Game.Tests.A".to_owned()]),
            ..TaskTestVerdict::default()
        })
    );
}

#[test]
fn the_runs_integrity_comes_back_through_find_latest_descendant() {
    let s = Store::new();
    let root = at(TaskStatus::Failed, None, 1000.0);
    let retry = at(TaskStatus::Completed, Some(&root), 2000.0);
    s.save(&[&root, &retry]);
    let plain = TaskTestVerdict {
        detail: "no test run observed".into(),
        ..TaskTestVerdict::default()
    };
    let verdict = TaskTestVerdict {
        run_integrity: Some(TaskRunIntegrity {
            run: RunIntegrity {
                terminal_keys: ["done", "task_stuck", "error"]
                    .map(|k| TerminalKey::parse(k).unwrap())
                    .to_vec(),
                worst: TerminalKey::parse("task_stuck").unwrap(),
                source: RunIntegritySource::Spine,
                worker_models: vec!["kimi-k2".to_owned(), "glm-5".to_owned()],
                nodes: Some(4.0),
                unverified_nodes: Some(1.0),
            },
            infrastructure_errors: Some(1.0),
        }),
        ..plain.clone()
    };
    s.verify(
        &retry.id,
        r#"{"detail":"no test run observed","runIntegrity":{"terminalKeys":["done","task_stuck","error"],"worst":"task_stuck","source":"spine","workerModels":["kimi-k2","glm-5"],"nodes":4,"unverifiedNodes":1,"infrastructureErrors":1}}"#,
    );
    assert_eq!(s.latest(&root.id).verification, Some(verdict));

    s.verify(
        &retry.id,
        r#"{"detail":"no test run observed","runIntegrity":{"terminalKeys":["stuck-ish"],"worst":"done","source":"spine","workerModels":[]}}"#,
    );
    assert_eq!(s.get(&retry.id).verification, Some(plain));
    s.verify(
        &retry.id,
        r#"{"detail":"no test run observed","runIntegrity":{"terminalKeys":["task_stuck"],"worst":"done","source":"spine","workerModels":[]}}"#,
    );
    let worst = s
        .get(&retry.id)
        .verification
        .and_then(|v| v.run_integrity)
        .map(|i| i.run.worst);
    assert_eq!(worst, TerminalKey::parse("task_stuck"));
}

#[test]
fn mark_cancelled_persists_the_reason_a_plain_cancel_leaves_none() {
    let s = Store::new();
    let superseded = task(TaskStatus::Executing);
    let plain = task(TaskStatus::Executing);
    s.save(&[&superseded, &plain]);
    s.storage
        .mark_cancelled(&superseded.id, Some(TaskCancelReason::Superseded))
        .unwrap();
    s.storage.mark_cancelled(&plain.id, None).unwrap();
    let loaded = s.get(&superseded.id);
    assert_eq!(loaded.status, TaskStatus::Cancelled);
    assert_eq!(loaded.cancel_reason, Some(TaskCancelReason::Superseded));
    assert_eq!(s.get(&plain.id).status, TaskStatus::Cancelled);
    assert_eq!(s.get(&plain.id).cancel_reason, None);
}

#[test]
fn touch_bumps_updated_at_without_adding_a_progress_row() {
    let s = Store::new();
    let task = at(TaskStatus::Executing, None, date_now() - 90.0 * 60_000.0);
    s.save(&[&task]);

    let stale: Vec<String> = s
        .storage
        .list_executing()
        .unwrap()
        .into_iter()
        .filter(|t| t.updated_at < date_now() - 60.0 * 60_000.0)
        .map(|t| t.id)
        .collect();
    assert!(stale.contains(&task.id));

    s.storage.touch(&task.id).unwrap();

    let executing = s.storage.list_executing().unwrap();
    let after = executing.iter().find(|t| t.id == task.id).unwrap();
    assert!(after.updated_at > date_now() - 60.0 * 60_000.0);
    assert!(after.progress.is_empty());
}

#[test]
fn includes_waiting_for_input_tasks_in_active_task_queries() {
    let s = Store::new();
    let waiting = task(TaskStatus::WaitingForInput);
    s.save(&[&waiting]);
    let active = s.storage.list_active_by_chat_id(&waiting.chat_id).unwrap();
    assert!(ids(active).contains(&waiting.id));
}

#[test]
fn recovers_waiting_for_input_tasks_as_incomplete_on_startup() {
    let s = Store::new();
    let waiting = task(TaskStatus::WaitingForInput);
    s.save(&[&waiting]);
    assert!(ids(s.storage.load_incomplete(None).unwrap()).contains(&waiting.id));
}

#[test]
fn treats_blocked_tasks_as_terminal_for_active_queries() {
    let s = Store::new();
    let blocked = task(TaskStatus::Blocked);
    s.save(&[&blocked]);
    let active = s.storage.list_active_by_chat_id(&blocked.chat_id).unwrap();
    let incomplete = s.storage.load_incomplete(None).unwrap();
    assert!(!ids(active).contains(&blocked.id));
    assert!(!ids(incomplete).contains(&blocked.id));
}

#[test]
fn bumps_updated_at_when_progress_is_added() {
    let s = Store::new();
    let task = Task {
        updated_at: date_now() - 10_000.0,
        ..task(TaskStatus::Executing)
    };
    s.save(&[&task]);

    let before = s.get(&task.id);
    s.progress(&task.id, "Running tools: file_read");
    let after = s.get(&task.id);

    assert!(after.updated_at > before.updated_at);
    assert_eq!(
        messages(&after).last().map(String::as_str),
        Some("Running tools: file_read")
    );
}

#[test]
fn migrates_legacy_task_tables_before_saving_new_metadata_fields() {
    let s = Store::new();
    let legacy = sb_sqlite::open_database(&s.dir.join("legacy-tasks.db")).unwrap();
    sb_sqlite::exec(
        &legacy,
        "CREATE TABLE tasks (
        id TEXT PRIMARY KEY,
        chat_id TEXT NOT NULL,
        channel_type TEXT NOT NULL,
        title TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'pending',
        prompt TEXT NOT NULL,
        result TEXT,
        error TEXT,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL,
        completed_at INTEGER,
        parent_id TEXT
      );",
    )
    .unwrap();
    drop(legacy);

    let legacy_storage = open_file(&s.dir, &s.db, "legacy-tasks.db");
    let content = UserContent::Blocks(vec![
        MessageContent::Text {
            text: "Look at this screenshot".into(),
        },
        MessageContent::Image {
            source: ImageSource::Base64 {
                media_type: "image/png".to_owned(),
                data: "YWJj".to_owned(),
            },
        },
    ]);
    let task = Task {
        conversation_id: Some("thread-7".to_owned()),
        user_id: Some("user-42".to_owned()),
        goal_root_id: Some("goal_root_1".to_owned()),
        origin: TaskOrigin::parse("daemon"),
        trigger_name: Some("nightly-scan".to_owned()),
        agent_id: Some("agent_7".to_owned()),
        force_shared_planning: Some(true),
        user_content: Some(content),
        attachments: Some(vec![Attachment {
            r#type: AttachmentType::parse("image").unwrap(),
            name: "diagram.png".to_owned().into(),
            url: None,
            data: Some(b"abc".to_vec()),
            mime_type: Some("image/png".to_owned()),
            size: Some(3.0),
        }]),
        ..task(TaskStatus::Executing)
    };
    legacy_storage.save(&task).unwrap();

    let loaded = legacy_storage.load(&task.id).unwrap().unwrap();
    legacy_storage.close().unwrap();

    assert_eq!(loaded.conversation_id.as_deref(), Some("thread-7"));
    assert_eq!(loaded.user_id.as_deref(), Some("user-42"));
    assert_eq!(loaded.goal_root_id.as_deref(), Some("goal_root_1"));
    assert_eq!(loaded.origin, TaskOrigin::parse("daemon"));
    assert!(loaded.origin.is_some());
    assert_eq!(loaded.trigger_name.as_deref(), Some("nightly-scan"));
    assert_eq!(loaded.agent_id.as_deref(), Some("agent_7"));
    assert_eq!(loaded.force_shared_planning, Some(true));
    assert_eq!(loaded.user_content, task.user_content);
    let attachment = &loaded.attachments.unwrap()[0];
    assert_eq!(attachment.r#type.as_str(), "image");
    assert_eq!(attachment.name, "diagram.png");
    assert_eq!(attachment.mime_type.as_deref(), Some("image/png"));
    assert_eq!(attachment.size, Some(3.0));
    assert_eq!(attachment.data.as_deref(), Some(&b"abc"[..]));
}

#[test]
fn returns_every_unfinished_descendant_at_any_depth_and_nothing_finished() {
    let s = Store::new();
    for (id, parent, status) in [
        ("root", None, TaskStatus::Cancelled),
        ("mid", Some("root"), TaskStatus::Completed),
        ("deep", Some("mid"), TaskStatus::Blocked),
        ("other", Some("mid"), TaskStatus::Executing),
        ("done", Some("mid"), TaskStatus::Failed),
        ("unrelated", None, TaskStatus::Blocked),
    ] {
        s.save(&[&Task {
            id: id.to_owned(),
            prompt: format!("p {id}").as_str().into(),
            parent_id: parent.map(str::to_owned),
            ..task(status)
        }]);
    }

    let live = |root: &str| ids(s.storage.list_live_in_lineage(root).unwrap());
    let mut from_root = live("root");
    from_root.sort();
    assert_eq!(from_root, ["deep", "other"]);
    assert_eq!(live("deep"), ["deep"]);
    assert_eq!(live("unrelated"), ["unrelated"]);
}

// ─── Retention and light listings ────────────────────────────────────────────

fn prune(s: &Store, max_progress_per_task: f64, now: Option<f64>) -> Pruned {
    s.storage
        .prune_history(PruneHistory {
            older_than_ms: 30.0 * DAY,
            max_progress_per_task,
            now,
        })
        .unwrap()
}

#[test]
fn prunes_only_whole_finished_lineages_past_the_cutoff_keeping_campaign_work() {
    let s = Store::new();
    let old = date_now();
    let now = old + 40.0 * DAY;
    let done_root = at(TaskStatus::Failed, None, old);
    let done_tip = at(TaskStatus::Completed, Some(&done_root), old + 1.0);
    let live_root = at(TaskStatus::Cancelled, None, old);
    let live_tip = at(TaskStatus::Blocked, Some(&live_root), old + 1.0);
    let recent_root = at(TaskStatus::Failed, None, old);
    let recent_tip = at(TaskStatus::Completed, Some(&recent_root), now - DAY);
    let campaign = Task {
        campaign_id: Some("camp_1".to_owned()),
        ..at(TaskStatus::Completed, None, old)
    };
    s.save(&[
        &done_root,
        &done_tip,
        &live_root,
        &live_tip,
        &recent_root,
        &recent_tip,
        &campaign,
    ]);
    s.progress(&done_tip.id, "step");

    let pruned = prune(&s, 500.0, Some(now));

    assert_eq!(
        pruned,
        Pruned {
            tasks: 2,
            progress: 1
        }
    );
    assert!(s.load(&done_root.id).is_none());
    assert!(s.load(&done_tip.id).is_none());
    for kept in [&live_root, &live_tip, &recent_root, &recent_tip, &campaign] {
        assert!(s.load(&kept.id).is_some());
    }
    assert_eq!(
        s.storage.find_lineage_root_id(&recent_tip.id).unwrap(),
        Some(recent_root.id.clone())
    );
}

#[test]
fn keeps_only_the_newest_progress_rows_of_a_task() {
    let s = Store::new();
    let task = task(TaskStatus::Executing);
    s.save(&[&task]);
    for i in 0..8 {
        s.progress(&task.id, &format!("step {i}"));
    }

    prune(&s, 3.0, None);

    assert_eq!(messages(&s.get(&task.id)), ["step 5", "step 6", "step 7"]);
}

#[test]
fn lists_incomplete_tasks_without_their_progress_when_asked() {
    let s = Store::new();
    let task = task(TaskStatus::Executing);
    s.save(&[&task]);
    s.progress(&task.id, "step");
    assert_eq!(
        s.storage.load_incomplete(None).unwrap()[0].progress.len(),
        1
    );
    let light = s.storage.load_incomplete(Some(false)).unwrap();
    assert_eq!(light[0].progress.len(), 0);
}

#[test]
fn names_the_goal_roots_goal_tree_retention_must_keep() {
    let s = Store::new();
    let old = date_now();
    let now = old + 40.0 * DAY;
    let goal = |task: Task, root: &str| Task {
        goal_root_id: Some(root.to_owned()),
        ..task
    };
    let stale = goal(at(TaskStatus::Paused, None, old), "goal_stale");
    let recent = goal(at(TaskStatus::Paused, None, now - DAY), "goal_recent");
    let campaign = Task {
        campaign_id: Some("camp_1".to_owned()),
        ..goal(at(TaskStatus::Completed, None, old), "goal_campaign")
    };
    s.save(&[&stale, &recent, &campaign]);

    let mut roots = s.storage.goal_roots_to_retain(now - 30.0 * DAY).unwrap();
    roots.sort();
    assert_eq!(roots, ["goal_campaign", "goal_recent"]);
}
