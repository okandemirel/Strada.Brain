//! `tasks/task-checkpoint-store.test.ts`. Shared channels (web, Slack, Discord) host several
//! users, and a checkpoint written by one must not be resumable by another (CWE-639); rows from
//! before there were user ids stay reachable through the chat alone.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use common::{TempDir, ready};
use sb_js::JsString;
use sb_js::json::Value;
use sb_records::checkpoint_store::{Checkpoint, CheckpointStage, TaskCheckpointStore};
use sb_sqlite::Db;

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as f64
}

/// `makeCheckpoint(overrides)`.
fn make(overrides: &[(&str, Value)]) -> Checkpoint {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let task = format!("task_{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let mut checkpoint = Checkpoint::new(
        task,
        "chat-1",
        now(),
        CheckpointStage::BudgetExceeded,
        "please finish the task",
        Vec::new(),
    );
    for (key, value) in overrides {
        checkpoint.set(key, value.clone());
    }
    checkpoint
}

struct Fixture {
    dir: TempDir,
    db: Db,
    store: TaskCheckpointStore,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new();
        let db = Db::spawn().unwrap();
        let mut store = open_store(&db, &dir);
        store.initialize().unwrap();
        Fixture { dir, db, store }
    }

    fn save(&self, overrides: &[(&str, Value)]) -> Checkpoint {
        let checkpoint = make(overrides);
        ready(self.store.save(&checkpoint)).unwrap();
        checkpoint
    }

    fn latest(&self, chat: &str, user: Option<&str>) -> Option<Checkpoint> {
        let user = user.map(JsString::from);
        ready(self.store.load_latest(&chat.into(), user.as_ref())).unwrap()
    }

    fn latest_for_user(&self, chat: &str, user: &str) -> Option<Checkpoint> {
        ready(self.store.load_latest_for_user(&chat.into(), &user.into())).unwrap()
    }

    fn by_task(&self, task: &str) -> Option<Checkpoint> {
        ready(self.store.load_by_task_id(&task.into())).unwrap()
    }

    fn query(&self, sql: &'static str, params: Vec<Value>) -> Vec<sb_js::json::Object> {
        let connection = sb_sqlite::open_database(&self.dir.join("task-checkpoints.db")).unwrap();
        sb_sqlite::all(&connection, sql, &params).unwrap()
    }
}

fn open_store(db: &Db, dir: &TempDir) -> TaskCheckpointStore {
    TaskCheckpointStore::new(db.clone(), dir.join("task-checkpoints.db"))
        .with_strada_home(dir.join("home"))
}

fn task_id(checkpoint: Option<&Checkpoint>) -> Option<String> {
    checkpoint
        .and_then(Checkpoint::task_id)
        .map(|s| s.to_string_lossy())
}

fn user_id(checkpoint: Option<&Checkpoint>) -> Option<String> {
    checkpoint
        .and_then(Checkpoint::user_id)
        .map(|s| s.to_string_lossy())
}

fn text(value: &str) -> Value {
    value.into()
}

#[test]
fn legacy_save_and_load_without_user_id_persists_null_user_id_and_is_retrievable() {
    let f = Fixture::new();
    f.save(&[("taskId", text("task-legacy"))]);
    let loaded = f.latest("chat-1", None);
    assert_eq!(task_id(loaded.as_ref()).as_deref(), Some("task-legacy"));
    assert_eq!(user_id(loaded.as_ref()), None);

    // The column really is NULL at the SQL layer.
    let rows = f.query(
        "SELECT user_id FROM task_checkpoints WHERE task_id = ?",
        vec![text("task-legacy")],
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get("user_id"), Some(&Value::Null));
}

#[test]
fn save_for_a_user_and_load_latest_without_user_id_still_returns_the_row() {
    let f = Fixture::new();
    f.save(&[("taskId", text("task-a")), ("userId", text("user-A"))]);
    let loaded = f.latest("chat-1", None);
    assert_eq!(task_id(loaded.as_ref()).as_deref(), Some("task-a"));
    assert_eq!(user_id(loaded.as_ref()).as_deref(), Some("user-A"));
}

#[test]
fn save_for_a_user_and_load_latest_for_that_user_returns_match() {
    let f = Fixture::new();
    f.save(&[("taskId", text("task-a")), ("userId", text("user-A"))]);
    let loaded = f.latest("chat-1", Some("user-A"));
    assert_eq!(task_id(loaded.as_ref()).as_deref(), Some("task-a"));
    assert_eq!(user_id(loaded.as_ref()).as_deref(), Some("user-A"));
}

#[test]
fn load_latest_for_another_user_falls_back_to_null_user_id_legacy_rows_only() {
    let f = Fixture::new();
    let a_now = now();
    f.save(&[
        ("taskId", text("task-a")),
        ("userId", text("user-A")),
        ("timestamp", a_now.into()),
    ]);
    f.save(&[
        ("taskId", text("task-legacy")),
        ("timestamp", (a_now - 1_000.0).into()),
    ]);
    let loaded = f.latest("chat-1", Some("user-B"));
    assert_eq!(task_id(loaded.as_ref()).as_deref(), Some("task-legacy"));
    assert_eq!(user_id(loaded.as_ref()), None);
}

#[test]
fn load_latest_for_user_of_another_users_checkpoint_returns_nothing() {
    let f = Fixture::new();
    f.save(&[("taskId", text("task-a")), ("userId", text("user-A"))]);
    assert_eq!(f.latest_for_user("chat-1", "user-B"), None);
}

#[test]
fn in_a_shared_chat_load_latest_for_user_returns_only_the_callers_checkpoint() {
    let f = Fixture::new();
    let now = now();
    for (task, user, timestamp) in [
        ("task-a", "user-A", now),
        // B is newer: the latest alone is not what is picked.
        ("task-b", "user-B", now + 1_000.0),
    ] {
        f.save(&[
            ("taskId", text(task)),
            ("chatId", text("chat-shared")),
            ("userId", text(user)),
            ("timestamp", timestamp.into()),
        ]);
    }
    for (task, user) in [("task-a", "user-A"), ("task-b", "user-B")] {
        let loaded = f.latest_for_user("chat-shared", user);
        assert_eq!(task_id(loaded.as_ref()).as_deref(), Some(task));
        assert_eq!(user_id(loaded.as_ref()).as_deref(), Some(user));
    }
    assert_eq!(f.latest_for_user("chat-shared", "user-C"), None);
}

#[test]
fn load_latest_for_user_rejects_empty_string_user_id() {
    let f = Fixture::new();
    f.save(&[("taskId", text("task-a")), ("userId", text("user-A"))]);
    assert_eq!(f.latest_for_user("chat-1", ""), None);
}

#[test]
fn list_recent_with_a_user_id_filters_to_the_caller_and_legacy_rows() {
    let f = Fixture::new();
    let base = now();
    f.save(&[
        ("taskId", text("task-a")),
        ("userId", text("user-A")),
        ("timestamp", base.into()),
    ]);
    f.save(&[
        ("taskId", text("task-b")),
        ("userId", text("user-B")),
        ("timestamp", (base + 1.0).into()),
    ]);
    f.save(&[
        ("taskId", text("task-legacy")),
        ("timestamp", (base + 2.0).into()),
    ]);
    let found = ready(
        f.store
            .list_recent(&"chat-1".into(), Some(10.0), Some(&"user-A".into())),
    )
    .unwrap();
    let ids: Vec<String> = found.iter().filter_map(|c| task_id(Some(c))).collect();
    assert!(ids.contains(&"task-a".to_owned()), "{ids:?}");
    assert!(ids.contains(&"task-legacy".to_owned()), "{ids:?}");
    assert!(!ids.contains(&"task-b".to_owned()), "{ids:?}");
}

fn column_names(f: &Fixture) -> Vec<String> {
    f.query("PRAGMA table_info(task_checkpoints)", Vec::new())
        .iter()
        .filter_map(|c| c.get("name").and_then(Value::as_str))
        .map(|s| s.to_string_lossy())
        .collect()
}

#[test]
fn migrate_is_idempotent_a_second_initialize_keeps_the_user_id_column() {
    let mut f = Fixture::new();
    f.store.close().unwrap();
    let mut second = open_store(&f.db, &f.dir);
    second.initialize().unwrap();
    ready(second.save(&make(&[
        ("taskId", text("task-after-remigrate")),
        ("userId", text("user-A")),
    ])))
    .unwrap();
    assert!(column_names(&f).contains(&"user_id".to_owned()));
    second.close().unwrap();
}

#[test]
fn legacy_null_user_id_rows_are_seen_by_chat_and_hidden_from_the_strict_lookup() {
    let f = Fixture::new();
    f.save(&[
        ("taskId", text("legacy-null-userid-row")),
        ("timestamp", (now() - 5_000.0).into()),
    ]);
    let loaded = f.latest("chat-1", None);
    assert_eq!(
        task_id(loaded.as_ref()).as_deref(),
        Some("legacy-null-userid-row")
    );
    assert_eq!(user_id(loaded.as_ref()), None);
    assert_eq!(f.latest_for_user("chat-1", "user-A"), None);
}

#[test]
fn concurrent_save_for_the_same_task_id_later_write_wins() {
    let f = Fixture::new();
    let now = now();
    let early = make(&[
        ("taskId", text("task-concurrent")),
        ("timestamp", now.into()),
    ]);
    let late = make(&[
        ("taskId", text("task-concurrent")),
        ("timestamp", (now + 500.0).into()),
        ("stage", CheckpointStage::ManualPause.as_str().into()),
    ]);
    // Both are started before either is awaited, as `Promise.all` does: the later call wins,
    // whatever the order of the awaits.
    let first = f.store.save(&early);
    let second = f.store.save(&late);
    ready(second).unwrap();
    ready(first).unwrap();
    let loaded = f.by_task("task-concurrent").unwrap();
    assert_eq!(task_id(Some(&loaded)).as_deref(), Some("task-concurrent"));
    assert_eq!(loaded.stage().unwrap(), &"manual_pause");
    assert_eq!(loaded.timestamp(), Some(now + 500.0));
}

#[test]
fn round_trips_the_owners_channel_and_conversation() {
    let f = Fixture::new();
    f.save(&[
        ("taskId", text("task-web")),
        ("chatId", text("conn-5b1d")),
        ("userId", text("profile-7")),
        ("channelType", text("web")),
        ("conversationId", text("profile-7")),
    ]);
    let loaded = f.by_task("task-web").unwrap();
    assert_eq!(user_id(Some(&loaded)).as_deref(), Some("profile-7"));
    assert_eq!(loaded.text("channelType").unwrap(), &"web");
    assert_eq!(loaded.text("conversationId").unwrap(), &"profile-7");
}

#[test]
fn clamps_the_channel_and_conversation_like_every_other_caller_supplied_string() {
    let f = Fixture::new();
    f.save(&[
        ("taskId", text("task-long-route")),
        ("channelType", "w".repeat(5_000).into()),
        ("conversationId", "c".repeat(5_000).into()),
    ]);
    let loaded = f.by_task("task-long-route").unwrap();
    assert_eq!(loaded.text("channelType").unwrap().len(), 64);
    assert_eq!(loaded.text("conversationId").unwrap().len(), 256);
}

// `TaskCheckpointStore — change review id`: a checkpoint is where "what did that run change,
// and can I undo it?" is asked from after a restart.

#[test]
fn round_trips_the_change_review_id_through_every_load() {
    let f = Fixture::new();
    f.save(&[
        ("taskId", text("task-with-review")),
        ("changeReviewId", text("9f3a1c2d")),
        ("userId", text("user-A")),
    ]);
    let listed = ready(f.store.list_recent(&"chat-1".into(), None, None)).unwrap();
    for loaded in [
        f.latest("chat-1", None),
        f.by_task("task-with-review"),
        f.latest_for_user("chat-1", "user-A"),
        listed.into_iter().next(),
    ] {
        assert_eq!(loaded.unwrap().text("changeReviewId").unwrap(), &"9f3a1c2d");
    }
}

#[test]
fn a_checkpoint_without_a_review_id_stays_without_one_and_an_empty_id_is_not_stored() {
    let f = Fixture::new();
    f.save(&[("taskId", text("task-no-review"))]);
    f.save(&[
        ("taskId", text("task-empty-review")),
        ("changeReviewId", text("")),
    ]);
    for task in ["task-no-review", "task-empty-review"] {
        assert_eq!(f.by_task(task).unwrap().text("changeReviewId"), None);
    }
}

#[test]
fn clamps_an_oversized_review_id_like_every_other_caller_supplied_string() {
    let f = Fixture::new();
    f.save(&[
        ("taskId", text("task-long-review")),
        ("changeReviewId", "x".repeat(5_000).into()),
    ]);
    let loaded = f.by_task("task-long-review").unwrap();
    assert_eq!(loaded.text("changeReviewId").unwrap().len(), 128);
}

// Beyond the original's file: what an independent check of the port found.

#[test]
fn the_row_is_there_when_save_returns_whether_or_not_the_outcome_is_awaited() {
    let f = Fixture::new();
    let unawaited = f.store.save(&make(&[("taskId", text("dropped"))]));
    drop(unawaited);
    assert!(f.by_task("dropped").is_some());
    let pending = f.store.save(&make(&[("taskId", text("pending"))]));
    assert!(
        f.store
            .load_by_task_id_sync(&"pending".into())
            .unwrap()
            .is_some()
    );
    ready(pending).unwrap();
}

/// A value a caller built, not one that was parsed, saved and dropped on a small stack.
#[test]
fn a_deeply_nested_property_is_saved_loaded_and_dropped_on_a_small_thread() {
    let run = || {
        let f = Fixture::new();
        let deep = (0..40_000).fold(Value::from("leaf"), |inner, _| Value::Array(vec![inner]));
        let saved = f.save(&[("taskId", text("deep")), ("deep", deep)]);
        let loaded = f.by_task("deep").unwrap();
        assert!(loaded.as_object().get("deep") == saved.as_object().get("deep"));
    };
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

/// The original has no test of `clearRun` in this file; the recorded `clear run:` sessions say
/// what goes and what stays.
#[test]
fn clear_run_removes_the_task_and_its_steps_and_no_other() {
    let f = Fixture::new();
    for task in [
        "run",
        "run:node-1",
        "run:node-1:sub",
        "run2",
        "Run:node",
        "a:run",
    ] {
        f.save(&[("taskId", text(task))]);
    }
    ready(f.store.clear_run(&"run".into())).unwrap();
    let left = f.query(
        "SELECT task_id FROM task_checkpoints ORDER BY task_id",
        Vec::new(),
    );
    let left: Vec<String> = left
        .iter()
        .filter_map(|row| row.get("task_id").and_then(Value::as_str))
        .map(|s| s.to_string_lossy())
        .collect();
    assert_eq!(left, ["Run:node", "a:run", "run2"]);
}
