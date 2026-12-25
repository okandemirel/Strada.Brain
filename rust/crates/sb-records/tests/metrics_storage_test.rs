//! Counterparts of `src/metrics/metrics-storage.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::atomic::{AtomicU32, Ordering};

use common::TempDir;
use sb_js::json::Value;
use sb_records::host::test_hooks::set_now;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_records::metrics::metrics_types::{
    CompletionStatus, InstinctLeaderboardEntry, MetricsAggregation, MetricsFilter, RetrievalMetric,
    TaskMetric, TaskType,
};

/// `Date.now()`, held for the whole of a test.
const NOW: f64 = 1_790_000_000_000.0;
const DAY: f64 = 86_400_000.0;

struct Store {
    dir: TempDir,
    db: sb_sqlite::Db,
    storage: MetricsStorage,
}

fn open_at(dir: &TempDir, db: &sb_sqlite::Db) -> MetricsStorage {
    let storage =
        MetricsStorage::new(db.clone(), dir.join("learning.db")).with_strada_home(dir.join("home"));
    storage.initialize().unwrap();
    storage
}

impl Store {
    fn new() -> Self {
        set_now(Some(NOW));
        let dir = TempDir::new();
        let db = sb_sqlite::Db::spawn().unwrap();
        let storage = open_at(&dir, &db);
        Store { dir, db, storage }
    }

    /// Closes and opens the same file again.
    fn reopen(&mut self) {
        self.storage.close().unwrap();
        self.storage = open_at(&self.dir, &self.db);
    }

    fn record(&self, metric: TaskMetric) {
        self.storage.record_task_metric(&metric).unwrap();
    }

    fn rows(&self, filter: MetricsFilter) -> Vec<TaskMetric> {
        self.storage.get_task_metrics(&filter).unwrap()
    }

    fn ids(&self) -> Vec<String> {
        self.rows(MetricsFilter::default())
            .into_iter()
            .map(|m| m.id)
            .collect()
    }

    fn agg(&self, filter: MetricsFilter) -> MetricsAggregation {
        self.storage.get_aggregation(&filter).unwrap()
    }

    fn board(&self, limit: Option<f64>) -> Vec<InstinctLeaderboardEntry> {
        self.storage.get_instinct_leaderboard(limit).unwrap()
    }

    fn retrievals(&self) -> Vec<RetrievalMetric> {
        self.storage.get_retrieval_metrics(None).unwrap()
    }
}

/// `createMetric()`.
fn metric() -> TaskMetric {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    TaskMetric {
        id: format!("metric_test_{}", NEXT.fetch_add(1, Ordering::Relaxed)),
        session_id: "chat_001".to_owned(),
        parent_task_id: None,
        task_type: TaskType::Interactive,
        task_description: "Fix the build error".into(),
        completion_status: CompletionStatus::Success,
        paor_iterations: 3.0,
        tool_call_count: 5.0,
        instinct_ids: ids(&[]),
        instinct_count: 0.0,
        started_at: NOW - 1000.0,
        completed_at: NOW,
        duration_ms: 1000.0,
    }
}

fn named(id: &str) -> TaskMetric {
    TaskMetric {
        id: id.to_owned(),
        ..metric()
    }
}

fn ids(list: &[&str]) -> Value {
    Value::Array(list.iter().map(|i| Value::from(*i)).collect())
}

fn with_instincts(base: TaskMetric, list: &[&str]) -> TaskMetric {
    TaskMetric {
        instinct_ids: ids(list),
        instinct_count: list.len() as f64,
        ..base
    }
}

fn retrieval(
    id: &str,
    time: f64,
    loaded: f64,
    scanned: f64,
    returned: f64,
    recorded_at: f64,
) -> RetrievalMetric {
    RetrievalMetric {
        id: id.to_owned(),
        retrieval_time_ms: time,
        candidates_loaded: loaded,
        instincts_scanned: scanned,
        scope_filtered: 0.0,
        insights_returned: returned,
        recorded_at,
    }
}

fn session(id: &str) -> MetricsFilter {
    MetricsFilter {
        session_id: Some(id.to_owned()),
        ..MetricsFilter::default()
    }
}

fn of_type(task_type: TaskType) -> MetricsFilter {
    MetricsFilter {
        task_type: Some(task_type),
        ..MetricsFilter::default()
    }
}

fn of_status(status: CompletionStatus) -> MetricsFilter {
    MetricsFilter {
        completion_status: Some(status),
        ..MetricsFilter::default()
    }
}

fn since(at: f64) -> MetricsFilter {
    MetricsFilter {
        since: Some(at),
        ..MetricsFilter::default()
    }
}

fn all() -> MetricsFilter {
    MetricsFilter::default()
}

/// `toBeCloseTo(expected, digits)`.
fn close(actual: f64, expected: f64, digits: i32) {
    let within = 0.5 * 10f64.powi(-digits);
    assert!((actual - expected).abs() < within, "{actual} != {expected}");
}

fn entry<'a>(board: &'a [InstinctLeaderboardEntry], id: &str) -> &'a InstinctLeaderboardEntry {
    board
        .iter()
        .find(|e| e.instinct_id == Value::from(id))
        .unwrap()
}

#[test]
fn should_create_task_metrics_table_in_the_database() {
    let s = Store::new();
    let second = open_at(&s.dir, &s.db);
    second.close().unwrap();
}

#[test]
fn should_insert_a_metric_row() {
    let s = Store::new();
    s.record(named("metric_insert_test"));
    assert_eq!(s.ids(), ["metric_insert_test"]);
}

#[test]
fn should_be_idempotent_on_duplicate_id() {
    let s = Store::new();
    let metric = named("metric_dup");
    s.record(metric.clone());
    s.record(TaskMetric {
        completion_status: CompletionStatus::Failure,
        ..metric
    });
    let rows = s.rows(all());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].completion_status, CompletionStatus::Failure);
}

#[test]
fn should_store_instinct_ids_as_json_array() {
    let s = Store::new();
    s.record(with_instincts(metric(), &["inst_001", "inst_002"]));
    let rows = s.rows(all());
    assert_eq!(rows[0].instinct_ids, ids(&["inst_001", "inst_002"]));
    assert_eq!(rows[0].instinct_count, 2.0);
}

#[test]
fn should_store_parent_task_id_for_subtasks() {
    let s = Store::new();
    s.record(TaskMetric {
        task_type: TaskType::Subtask,
        parent_task_id: Some("metric_parent_001".to_owned()),
        ..metric()
    });
    assert_eq!(
        s.rows(all())[0].parent_task_id.as_deref(),
        Some("metric_parent_001")
    );
}

/// The four rows of `describe("getTaskMetrics")`.
fn four() -> Store {
    use CompletionStatus::{Failure, Partial, Success};
    use TaskType::{Background, Interactive, Subtask};
    let s = Store::new();
    for (id, chat, task_type, status, at, parent) in [
        ("m1", "chat_001", Interactive, Success, 1000.0, None),
        ("m2", "chat_001", Background, Failure, 2000.0, None),
        ("m3", "chat_002", Interactive, Partial, 3000.0, None),
        ("m4", "chat_002", Subtask, Success, 4000.0, Some("m3")),
    ] {
        s.record(TaskMetric {
            session_id: chat.to_owned(),
            task_type,
            completion_status: status,
            completed_at: at,
            parent_task_id: parent.map(str::to_owned),
            ..named(id)
        });
    }
    s
}

#[test]
fn should_return_all_rows_with_empty_filter() {
    assert_eq!(four().rows(all()).len(), 4);
}

#[test]
fn should_filter_by_session_id() {
    let rows = four().rows(session("chat_002"));
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.session_id == "chat_002"));
}

#[test]
fn should_filter_by_task_type() {
    assert_eq!(four().rows(of_type(TaskType::Interactive)).len(), 2);
}

#[test]
fn should_filter_by_completion_status() {
    assert_eq!(four().rows(of_status(CompletionStatus::Success)).len(), 2);
}

#[test]
fn should_filter_by_since_timestamp() {
    assert_eq!(four().rows(since(2500.0)).len(), 2);
}

#[test]
fn should_filter_by_until_timestamp() {
    let filter = MetricsFilter {
        until: Some(2500.0),
        ..all()
    };
    assert_eq!(four().rows(filter).len(), 2);
}

#[test]
fn should_respect_limit() {
    let filter = MetricsFilter {
        limit: Some(2.0),
        ..all()
    };
    assert_eq!(four().rows(filter).len(), 2);
}

/// The three rows of `describe("getAggregation")`.
fn three() -> Store {
    use CompletionStatus::{Failure, Partial, Success};
    let s = Store::new();
    for (id, chat, status, iterations, calls, instincts) in [
        ("a1", "chat_001", Success, 4.0, 10.0, &["inst_1"][..]),
        ("a2", "chat_001", Failure, 2.0, 6.0, &[][..]),
        (
            "a3",
            "chat_002",
            Partial,
            6.0,
            8.0,
            &["inst_1", "inst_2"][..],
        ),
    ] {
        s.record(with_instincts(
            TaskMetric {
                session_id: chat.to_owned(),
                completion_status: status,
                paor_iterations: iterations,
                tool_call_count: calls,
                ..named(id)
            },
            instincts,
        ));
    }
    s
}

#[test]
fn should_return_correct_totals_across_all_metrics() {
    let agg = three().agg(all());
    assert_eq!(agg.total_tasks, 3.0);
    assert_eq!(agg.success_count, 1.0);
    assert_eq!(agg.failure_count, 1.0);
    assert_eq!(agg.partial_count, 1.0);
}

#[test]
fn should_compute_completion_rate_correctly() {
    close(three().agg(all()).completion_rate, 1.0 / 3.0, 5);
}

#[test]
fn should_compute_average_iterations_and_tool_calls() {
    let agg = three().agg(all());
    close(agg.avg_iterations, 4.0, 5);
    assert_eq!(agg.avg_tool_calls, 8.0);
}

#[test]
fn should_compute_instinct_reuse_metrics() {
    let agg = three().agg(all());
    assert_eq!(agg.tasks_with_instincts, 2.0);
    close(agg.instinct_reuse_pct, (2.0 / 3.0) * 100.0, 1);
    assert_eq!(agg.avg_instincts_per_informed_task, 1.5);
}

#[test]
fn should_filter_aggregation_by_session_id_correctly() {
    let agg = three().agg(session("chat_001"));
    assert_eq!(agg.total_tasks, 2.0);
    assert_eq!(agg.success_count, 1.0);
    assert_eq!(agg.failure_count, 1.0);
}

#[test]
fn should_filter_by_task_type_excluding_background_and_subtask() {
    let s = three();
    s.record(TaskMetric {
        task_type: TaskType::Background,
        paor_iterations: 0.0,
        tool_call_count: 3.0,
        ..named("a4")
    });
    assert_eq!(s.agg(of_type(TaskType::Interactive)).total_tasks, 3.0);
}

#[test]
fn counts_a_delegated_subtask_apart_from_the_top_level_tasks() {
    let s = three();
    s.record(TaskMetric {
        session_id: "delegation-1".to_owned(),
        task_type: TaskType::Subtask,
        parent_task_id: Some("a1".to_owned()),
        completion_status: CompletionStatus::Failure,
        paor_iterations: 9.0,
        tool_call_count: 20.0,
        ..named("s1")
    });
    let total = s.agg(all());
    assert_eq!(total.total_tasks, 3.0);
    assert_eq!(total.failure_count, 1.0);
    assert_eq!(total.avg_tool_calls, 8.0);
    assert_eq!(s.agg(session("delegation-1")).total_tasks, 0.0);
    let subtasks = s.agg(of_type(TaskType::Subtask));
    assert_eq!(subtasks.total_tasks, 1.0);
    assert_eq!(subtasks.success_count, 0.0);
    assert_eq!(subtasks.failure_count, 1.0);
    assert_eq!(subtasks.completion_rate, 0.0);
    let rows = s.rows(session("delegation-1"));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "s1");
    assert_eq!(rows[0].task_type, TaskType::Subtask);
    assert_eq!(rows[0].parent_task_id.as_deref(), Some("a1"));
}

#[test]
fn should_return_zeroes_for_empty_result_set() {
    let agg = three().agg(session("nonexistent"));
    assert_eq!(agg.total_tasks, 0.0);
    assert_eq!(agg.completion_rate, 0.0);
    assert_eq!(agg.avg_iterations, 0.0);
    assert_eq!(agg.avg_tool_calls, 0.0);
    assert_eq!(agg.instinct_reuse_pct, 0.0);
    assert_eq!(agg.avg_instincts_per_informed_task, 0.0);
}

/// The three rows of `describe("getInstinctLeaderboard")`.
fn ranked() -> Store {
    use CompletionStatus::{Failure, Success};
    let s = Store::new();
    for (id, status, instincts) in [
        ("lb1", Success, &["inst_alpha", "inst_beta"][..]),
        ("lb2", Failure, &["inst_alpha"][..]),
        ("lb3", Success, &["inst_alpha", "inst_gamma"][..]),
    ] {
        s.record(with_instincts(
            TaskMetric {
                completion_status: status,
                ..named(id)
            },
            instincts,
        ));
    }
    s
}

#[test]
fn should_return_instinct_ids_ranked_by_usage_count() {
    let board = ranked().board(None);
    assert_eq!(board.len(), 3);
    assert_eq!(board[0].instinct_id, Value::from("inst_alpha"));
    assert_eq!(board[0].usage_count, 3.0);
}

#[test]
fn should_compute_success_rate_per_instinct() {
    let board = ranked().board(None);
    close(entry(&board, "inst_alpha").task_success_rate, 2.0 / 3.0, 5);
    assert_eq!(entry(&board, "inst_beta").task_success_rate, 1.0);
}

#[test]
fn should_respect_limit_parameter() {
    assert_eq!(ranked().board(Some(2.0)).len(), 2);
}

#[test]
fn should_close_the_database_connection_without_error() {
    assert!(Store::new().storage.close().is_ok());
}

// ─── Retention ───────────────────────────────────────────────────────────────

fn seed_and_reopen(s: &mut Store) {
    use CompletionStatus::{Failure, Success};
    let old = NOW - 100.0 * DAY;
    for (id, chat, status, iterations, calls, instincts, count, started, completed) in [
        (
            "old1",
            "chat_old",
            Success,
            2.0,
            4.0,
            &["inst_a"][..],
            1.0,
            old - 10.0,
            old,
        ),
        (
            "old2",
            "chat_old",
            Failure,
            4.0,
            6.0,
            &["inst_a", "inst_b"][..],
            2.0,
            old - 10.0,
            old + 1000.0,
        ),
        (
            "new1",
            "chat_new",
            Success,
            6.0,
            2.0,
            &["inst_a"][..],
            3.0,
            NOW - 1000.0,
            NOW - DAY,
        ),
    ] {
        s.record(TaskMetric {
            session_id: chat.to_owned(),
            completion_status: status,
            paor_iterations: iterations,
            tool_call_count: calls,
            instinct_ids: ids(instincts),
            instinct_count: count,
            started_at: started,
            completed_at: completed,
            ..named(id)
        });
    }
    for metric in [
        retrieval("r_old", 10.0, 12.0, 4.0, 2.0, old),
        retrieval("r_new", 30.0, 20.0, 8.0, 4.0, NOW - DAY),
    ] {
        s.storage.record_retrieval_metric(&metric).unwrap();
    }
    s.reopen();
}

#[test]
fn prunes_raw_rows_older_than_90_days_at_initialize() {
    let mut s = Store::new();
    seed_and_reopen(&mut s);
    assert_eq!(s.ids(), ["new1"]);
    let kept: Vec<String> = s.retrievals().into_iter().map(|m| m.id).collect();
    assert_eq!(kept, ["r_new"]);
}

#[test]
fn keeps_all_time_aggregates_exact_across_the_pruned_rows() {
    let mut s = Store::new();
    seed_and_reopen(&mut s);
    let total = s.agg(all());
    assert_eq!(total.total_tasks, 3.0);
    assert_eq!(total.success_count, 2.0);
    assert_eq!(total.failure_count, 1.0);
    close(total.avg_iterations, 4.0, 10);
    close(total.avg_tool_calls, 4.0, 10);
    assert_eq!(total.tasks_with_instincts, 3.0);
    close(total.avg_instincts_per_informed_task, 2.0, 10);

    assert_eq!(s.agg(session("chat_old")).total_tasks, 2.0);
    assert_eq!(s.agg(of_status(CompletionStatus::Failure)).total_tasks, 1.0);
    assert_eq!(s.agg(since(NOW - 7.0 * DAY)).total_tasks, 1.0);
    assert_eq!(s.agg(since(NOW - 365.0 * DAY)).total_tasks, 3.0);

    let retrievals = s.storage.get_retrieval_aggregation(None).unwrap();
    assert_eq!(retrievals.retrievals, 2.0);
    close(retrievals.avg_retrieval_time_ms, 20.0, 10);
    close(retrievals.avg_insights_returned, 3.0, 10);

    let board = s.board(None);
    let a = entry(&board, "inst_a");
    assert_eq!(a.usage_count, 3.0);
    close(a.task_success_rate, 2.0 / 3.0, 10);
    assert_eq!(entry(&board, "inst_b").usage_count, 1.0);
}

#[test]
fn keeps_a_pruned_subtask_out_of_the_top_level_totals_and_counts_it_when_asked() {
    let mut s = Store::new();
    let old = NOW - 100.0 * DAY;
    s.record(TaskMetric {
        session_id: "delegation-x".to_owned(),
        task_type: TaskType::Subtask,
        parent_task_id: Some("old1".to_owned()),
        completion_status: CompletionStatus::Failure,
        started_at: old - 10.0,
        completed_at: old,
        ..named("sub_old")
    });
    seed_and_reopen(&mut s);
    assert_eq!(s.ids(), ["new1"]);
    assert_eq!(s.agg(all()).total_tasks, 3.0);
    assert_eq!(s.agg(all()).failure_count, 1.0);
    let subtasks = s.agg(of_type(TaskType::Subtask));
    assert_eq!(subtasks.total_tasks, 1.0);
    assert_eq!(subtasks.failure_count, 1.0);
}

#[test]
fn does_not_count_a_pruned_row_twice_when_retention_runs_again() {
    let mut s = Store::new();
    seed_and_reopen(&mut s);
    s.storage.apply_retention(None).unwrap();
    s.storage.apply_retention(Some(NOW + DAY)).unwrap();
    assert_eq!(s.agg(all()).total_tasks, 3.0);
    let retrievals = s.storage.get_retrieval_aggregation(None).unwrap();
    assert_eq!(retrievals.retrievals, 2.0);
}

// ─── How much learning a retrieval had to work with ──────────────────────────

#[test]
fn keeps_the_candidates_and_the_matches_apart_in_the_row_and_after_retention() {
    let mut s = Store::new();
    for metric in [
        retrieval("r_nomatch", 7.0, 31.0, 0.0, 0.0, NOW - DAY),
        retrieval("r_empty", 3.0, 0.0, 0.0, 0.0, NOW - 2.0 * DAY),
    ] {
        s.storage.record_retrieval_metric(&metric).unwrap();
    }
    let rows: Vec<(String, f64, f64, f64)> = s
        .retrievals()
        .into_iter()
        .map(|r| {
            (
                r.id,
                r.candidates_loaded,
                r.instincts_scanned,
                r.insights_returned,
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("r_nomatch".to_owned(), 31.0, 0.0, 0.0),
            ("r_empty".to_owned(), 0.0, 0.0, 0.0),
        ]
    );

    s.storage
        .record_retrieval_metric(&retrieval("r_old", 5.0, 11.0, 2.0, 1.0, NOW - 100.0 * DAY))
        .unwrap();
    s.reopen();
    let kept: Vec<String> = s.retrievals().into_iter().map(|r| r.id).collect();
    assert_eq!(kept, ["r_nomatch", "r_empty"]);
    let total = s.storage.get_retrieval_aggregation(None).unwrap();
    assert_eq!(total.retrievals, 3.0);
    close(total.avg_candidates_loaded, 42.0 / 3.0, 10);
    close(total.avg_insights_returned, 1.0 / 3.0, 10);
}

#[test]
fn adds_the_column_to_a_store_written_before_it_existed() {
    let mut s = Store::new();
    s.storage.close().unwrap();
    let file = s.dir.join("learning.db");
    std::fs::remove_file(&file).unwrap();
    let legacy = sb_sqlite::open_database(&file).unwrap();
    sb_sqlite::exec(
        &legacy,
        "CREATE TABLE retrieval_metrics (
      id TEXT PRIMARY KEY, retrieval_time_ms INTEGER NOT NULL, instincts_scanned INTEGER NOT NULL DEFAULT 0,
      scope_filtered INTEGER NOT NULL DEFAULT 0, insights_returned INTEGER NOT NULL DEFAULT 0, recorded_at INTEGER NOT NULL)",
    )
    .unwrap();
    sb_sqlite::run(
        &legacy,
        "INSERT INTO retrieval_metrics VALUES ('r_legacy', 9, 3, 0, 1, ?)",
        &[Value::Number(NOW - 60_000.0)],
    )
    .unwrap();
    drop(legacy);

    s.storage = open_at(&s.dir, &s.db);
    s.storage
        .record_retrieval_metric(&retrieval("r_after", 4.0, 17.0, 1.0, 1.0, NOW))
        .unwrap();
    let rows = s.retrievals();
    let by_id = |id: &str| rows.iter().find(|r| r.id == id).unwrap();
    assert_eq!(by_id("r_after").candidates_loaded, 17.0);
    let old = by_id("r_legacy");
    assert_eq!(old.candidates_loaded, 0.0);
    assert_eq!(old.instincts_scanned, 3.0);
    assert_eq!(old.insights_returned, 1.0);
}
