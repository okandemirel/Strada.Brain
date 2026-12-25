//! `src/learning/storage/learning-storage.test.ts`.
//!
//! `createTrajectoryImmediate` and `recordObservationImmediate` are not ported: the same rows
//! are made with the buffered writer and a flush. `getErrorPatterns` is not ported: the rows are
//! read with SQL.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, dead_code)]

#[path = "common/records.rs"]
mod records;

use std::cell::Cell;

use sb_contracts::learning::types::{InstinctStatus, ScopeType, TrustLevel};
use sb_js::json::{self, Object, Value};
use sb_learning::learning::storage::learning_storage::*;
use sb_replay::TempDir;
use sb_sqlite::Db;

const NOW: f64 = 1_800_000_000_000.0;

struct World {
    db: Db,
    dir: TempDir,
    storage: LearningStorage,
}

impl World {
    fn path(&self) -> String {
        self.dir.join("test.db")
    }

    fn open(&self) -> LearningStorage {
        let storage =
            LearningStorage::with_strada_home(self.db.clone(), self.path(), self.dir.join("home"));
        storage.initialize().unwrap();
        storage
    }

    fn all(&self, sql: &str, params: &[Value]) -> Vec<Object> {
        let (db, handle) = self.storage.get_database().unwrap();
        let (sql, params) = (sql.to_owned(), params.to_vec());
        db.with(&handle, move |c| sb_sqlite::all(c, &sql, &params))
            .unwrap()
    }

    fn run(&self, sql: &str, params: &[Value]) {
        let (db, handle) = self.storage.get_database().unwrap();
        let (sql, params) = (sql.to_owned(), params.to_vec());
        db.with(&handle, move |c| sb_sqlite::run(c, &sql, &params))
            .unwrap();
    }
}

/// A new storage on a new database, on the logic thread.
fn with_world(test: impl FnOnce(&mut World) + 'static) {
    let done = sb_rt::run(async move {
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let storage =
            LearningStorage::with_strada_home(db.clone(), dir.join("test.db"), dir.join("home"));
        storage.initialize().unwrap();
        let mut world = World { db, dir, storage };
        test(&mut world);
        world.storage.close().unwrap();
    });
    done.unwrap();
}

/// An object literal with members replaced.
fn literal(text: &str, over: &str) -> Value {
    let mut base = json::parse(text).unwrap().as_object().unwrap().clone();
    for (key, value) in json::parse(over).unwrap().as_object().unwrap().iter() {
        base.insert(key.clone(), value.clone());
    }
    Value::Object(base)
}

thread_local!(static NEXT: Cell<u32> = const { Cell::new(0) });

fn uuid() -> String {
    NEXT.with(|n| {
        n.set(n.get() + 1);
        format!("uuid-{}", n.get())
    })
}

fn instinct(over: &str) -> sb_contracts::learning::types::Instinct {
    let base = format!(
        r#"{{"id":"{}","name":"Test Instinct","type":"error_fix","status":"proposed",
        "confidence":0.5,"triggerPattern":"CS0246","action":"Add using directive",
        "contextConditions":[{{"type":"error_code","value":"CS0246","match":"include"}}],
        "stats":{{"timesSuggested":0,"timesApplied":0,"timesFailed":0,"successRate":0}},
        "createdAt":{NOW},"updatedAt":{NOW}}}"#,
        uuid()
    );
    records::instinct(&literal(&base, over))
}

fn trajectory(over: &str) -> sb_contracts::learning::types::Trajectory {
    let base = format!(
        r#"{{"id":"{}","sessionId":"session-1","taskDescription":"Test task",
        "steps":[{{"stepNumber":1,"toolName":"dotnet_build","input":{{}},"output":"Error",
        "isError":true,"timestamp":{NOW}}}],
        "outcome":{{"success":true,"totalSteps":1,"hadErrors":true,"errorCount":1,"durationMs":1000}},
        "appliedInstinctIds":[],"createdAt":{NOW},"processed":false}}"#,
        uuid()
    );
    records::trajectory(&literal(&base, over))
}

fn observation(over: &str) -> sb_contracts::learning::types::Observation {
    let base = format!(
        r#"{{"id":"{}","type":"tool_use","sessionId":"session-1","toolName":"dotnet_build",
        "input":{{}},"output":"Success","success":true,"timestamp":{NOW},"processed":false}}"#,
        uuid()
    );
    records::observation(&literal(&base, over))
}

/// `createTrajectory` and a flush: the row is there.
fn create_trajectory_now(s: &LearningStorage, t: sb_contracts::learning::types::Trajectory) {
    s.create_trajectory(t).unwrap();
    s.flush().unwrap();
}

fn record_observation_now(s: &LearningStorage, o: sb_contracts::learning::types::Observation) {
    s.record_observation(o).unwrap();
    s.flush().unwrap();
}

fn verdict(
    id: &str,
    trajectory_id: &str,
    judge: &str,
    score: f64,
    at: f64,
) -> sb_contracts::learning::types::Verdict {
    records::verdict(
        &json::parse(&format!(
            r#"{{"id":"{id}","trajectoryId":"{trajectory_id}","judgeType":"{judge}","judgeId":"j",
        "score":{score},"dimensions":{{"efficiency":{score},"correctness":{score},
        "quality":{score},"bestPractices":{score}}},"createdAt":{at}}}"#
        ))
        .unwrap(),
    )
}

fn text(row: &Object, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

fn number(row: &Object, key: &str) -> f64 {
    row.get(key).and_then(Value::as_number).unwrap()
}

fn by_status(s: &LearningStorage, status: &str) -> Vec<String> {
    s.get_instincts(&InstinctFilter {
        status: Some(status.into()),
        ..Default::default()
    })
    .unwrap()
    .into_iter()
    .map(|i| i.id)
    .collect()
}

// ─── Instinct Operations ─────────────────────────────────────────────────────

#[test]
fn should_create_and_retrieve_an_instinct() {
    with_world(|w| {
        let i = instinct("{}");
        w.storage.create_instinct(&i, None).unwrap();
        let got = w.storage.get_instinct(&i.id).unwrap().unwrap();
        assert_eq!(got.name, i.name);
        assert_eq!(got.r#type, i.r#type);
    });
}

#[test]
fn should_round_trip_instinct_provenance_fields() {
    with_world(|w| {
        let i = instinct(
            r#"{"sourceTrajectoryIds":["traj_alpha","traj_beta"],"tags":["self-improving","workflow"]}"#,
        );
        w.storage.create_instinct(&i, None).unwrap();
        let got = w.storage.get_instinct(&i.id).unwrap().unwrap();
        assert_eq!(got.source_trajectory_ids, i.source_trajectory_ids);
        assert_eq!(got.tags, i.tags);
    });
}

#[test]
fn should_return_null_for_non_existent_instinct() {
    with_world(|w| assert!(w.storage.get_instinct("non-existent-id").unwrap().is_none()));
}

#[test]
fn should_update_an_existing_instinct() {
    with_world(|w| {
        let mut i = instinct("{}");
        w.storage.create_instinct(&i, None).unwrap();
        i.confidence = 0.9;
        i.status = InstinctStatus::from("active");
        w.storage.update_instinct(&i).unwrap();
        let got = w.storage.get_instinct(&i.id).unwrap().unwrap();
        assert_eq!(got.confidence, 0.9);
        assert_eq!(got.status.as_str(), "active");
    });
}

#[test]
fn should_filter_instincts_by_status() {
    with_world(|w| {
        let active = instinct(r#"{"status":"active","confidence":0.8}"#);
        let proposed = instinct(r#"{"status":"proposed","confidence":0.4}"#);
        w.storage.create_instinct(&active, None).unwrap();
        w.storage.create_instinct(&proposed, None).unwrap();
        assert_eq!(by_status(&w.storage, "active"), vec![active.id]);
    });
}

#[test]
fn should_filter_instincts_by_minimum_confidence() {
    with_world(|w| {
        let high = instinct(r#"{"confidence":0.9}"#);
        let low = instinct(r#"{"confidence":0.3}"#);
        w.storage.create_instinct(&high, None).unwrap();
        w.storage.create_instinct(&low, None).unwrap();
        let got = w
            .storage
            .get_instincts(&InstinctFilter {
                min_confidence: Some(0.7),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, high.id);
    });
}

// `deleteInstinct` is not ported: the delete that is, takes the instinct away.
#[test]
fn should_delete_an_instinct() {
    with_world(|w| {
        let i = instinct("{}");
        w.storage.create_instinct(&i, None).unwrap();
        w.storage
            .delete_lowest_confidence_instincts("proposed", 1.0, None)
            .unwrap();
        assert!(w.storage.get_instinct(&i.id).unwrap().is_none());
    });
}

fn scores_of(s: &LearningStorage, id: &str) -> Vec<(String, f64, f64)> {
    s.get_latest_trajectory_verdict_scores(&[id.to_owned()])
        .unwrap()
        .into_iter()
        .map(|(id, v)| (id, v.score, v.created_at))
        .collect()
}

// ─── Trajectory Operations ───────────────────────────────────────────────────

#[test]
fn should_create_and_retrieve_a_trajectory() {
    with_world(|w| {
        let t = trajectory("{}");
        create_trajectory_now(&w.storage, t.clone());
        let got = w.storage.get_trajectory(&t.id).unwrap().unwrap();
        assert_eq!(got.task_description, t.task_description);
        assert_eq!(got.steps.len(), 1);
    });
}

#[test]
fn should_persist_chat_id_and_task_run_id_for_trajectories() {
    with_world(|w| {
        let t = trajectory(r#"{"chatId":"chat-031","taskRunId":"taskrun_level_031"}"#);
        create_trajectory_now(&w.storage, t.clone());
        let got = w.storage.get_trajectory(&t.id).unwrap().unwrap();
        assert_eq!(got.chat_id.as_deref(), Some("chat-031"));
        assert_eq!(got.task_run_id.as_deref(), Some("taskrun_level_031"));
    });
}

#[test]
fn should_retrieve_trajectories_by_task_run_id_with_optional_chat_scoping() {
    with_world(|w| {
        for (chat, at) in [("chat-current", 100), ("chat-other", 200)] {
            let t = trajectory(&format!(
                r#"{{"chatId":"{chat}","taskRunId":"taskrun_shared","createdAt":{at}}}"#
            ));
            create_trajectory_now(&w.storage, t);
        }
        let chat = |scope| {
            w.storage
                .get_trajectory_by_task_run("taskrun_shared", scope)
                .unwrap()
                .unwrap()
                .chat_id
                .unwrap()
        };
        assert_eq!(chat(Some("chat-current")), "chat-current");
        assert_eq!(chat(None), "chat-other");
    });
}

#[test]
fn prefers_the_strongest_judge_type_before_recency_when_picking_a_trajectory_verdict_score() {
    with_world(|w| {
        let t = trajectory("{}");
        create_trajectory_now(&w.storage, t.clone());
        let s = &w.storage;
        s.record_verdict(&verdict("verdict_human", &t.id, "human", 0.35, 1000.0))
            .unwrap();
        s.record_verdict(&verdict(
            "verdict_auto_newer",
            &t.id,
            "automated",
            0.92,
            2000.0,
        ))
        .unwrap();
        assert_eq!(scores_of(s, &t.id), [(t.id.clone(), 0.35, 1000.0)]);
    });
}

#[test]
fn accepts_hybrid_verdicts_in_the_sqlite_schema() {
    with_world(|w| {
        let t = trajectory("{}");
        create_trajectory_now(&w.storage, t.clone());
        w.storage
            .record_verdict(&verdict("verdict_hybrid", &t.id, "hybrid", 0.75, 1500.0))
            .unwrap();
    });
}

#[test]
fn breaks_verdict_ties_deterministically_when_timestamps_match() {
    with_world(|w| {
        let t = trajectory("{}");
        create_trajectory_now(&w.storage, t.clone());
        let s = &w.storage;
        s.record_verdict(&verdict("verdict_first", &t.id, "human", 0.2, 3000.0))
            .unwrap();
        s.record_verdict(&verdict("verdict_second", &t.id, "human", 0.8, 3000.0))
            .unwrap();
        assert_eq!(scores_of(s, &t.id), [(t.id.clone(), 0.8, 3000.0)]);
    });
}

#[test]
fn should_get_unprocessed_trajectories() {
    with_world(|w| {
        let unprocessed = trajectory("{}");
        let processed = trajectory(r#"{"processed":true}"#);
        w.storage.create_trajectory(unprocessed.clone()).unwrap();
        w.storage.create_trajectory(processed).unwrap();
        w.storage.flush().unwrap();
        let got = w.storage.get_unprocessed_trajectories(Some(10.0)).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, unprocessed.id);
    });
}

#[test]
fn should_mark_trajectories_as_processed() {
    with_world(|w| {
        let t = trajectory("{}");
        w.storage.create_trajectory(t.clone()).unwrap();
        w.storage.mark_trajectories_processed(&[t.id]).unwrap();
        assert!(
            w.storage
                .get_unprocessed_trajectories(Some(10.0))
                .unwrap()
                .is_empty()
        );
    });
}

// ─── Observation Operations ──────────────────────────────────────────────────

#[test]
fn should_record_and_retrieve_observations() {
    with_world(|w| {
        let o = observation("{}");
        record_observation_now(&w.storage, o.clone());
        let got = w.storage.get_unprocessed_observations(Some(10.0)).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, o.id);
    });
}

#[test]
fn should_mark_observations_as_processed() {
    with_world(|w| {
        let o = observation("{}");
        w.storage.record_observation(o.clone()).unwrap();
        w.storage.mark_observations_processed(&[o.id]).unwrap();
        assert!(
            w.storage
                .get_unprocessed_observations(Some(10.0))
                .unwrap()
                .is_empty()
        );
    });
}

#[test]
fn prune_processed_observations_deletes_only_processed_rows_older_than_the_cutoff_and_reports_the_count()
 {
    with_world(|w| {
        for (id, at, processed) in [
            ("old_done", NOW - 3000.0, true),
            ("old_pending", NOW - 3000.0, false),
            ("new_done", NOW, true),
        ] {
            let o = observation(&format!(
                r#"{{"id":"{id}","timestamp":{at},"processed":{processed}}}"#
            ));
            w.storage.record_observation(o).unwrap();
        }
        assert_eq!(
            w.storage
                .prune_processed_observations(NOW - 1000.0)
                .unwrap(),
            1.0
        );
        let ids: Vec<String> = w
            .all("SELECT id FROM observations ORDER BY id", &[])
            .iter()
            .map(|r| text(r, "id"))
            .collect();
        assert_eq!(ids, ["new_done", "old_pending"]);
    });
}

const INSERT_ROW: &str = "INSERT INTO observations (id, type, session_id, tool_name, input, output, success, error_details, correction, timestamp, processed)
           VALUES (?, 'tool_use', 'sess-index-test', 'tool', '{}', 'ok', 1, NULL, NULL, ?, ?)";

#[test]
fn get_unprocessed_observations_returns_only_unprocessed_rows_in_ascending_timestamp_order_and_respects_limit()
 {
    with_world(|w| {
        let mut unprocessed = Vec::new();
        for i in 0..5 {
            let id = uuid();
            unprocessed.push(id.clone());
            let at = NOW + f64::from(i) * 1000.0;
            w.run(INSERT_ROW, &[id.as_str().into(), at.into(), 0.0.into()]);
        }
        for i in 0..3 {
            let at = NOW + f64::from(i) * 500.0;
            w.run(INSERT_ROW, &[uuid().as_str().into(), at.into(), 1.0.into()]);
        }
        let got = w.storage.get_unprocessed_observations(Some(3.0)).unwrap();
        assert_eq!(got.len(), 3);
        assert!(got.windows(2).all(|p| p[1].timestamp >= p[0].timestamp));
        assert!(got.iter().all(|o| !o.processed));
        let ids: Vec<String> = got.into_iter().map(|o| o.id).collect();
        assert_eq!(ids, unprocessed[..3]);
    });
}

#[test]
fn explain_query_plan_for_get_unprocessed_observations_uses_idx_observations_processed_timestamp_on_a_large_table()
 {
    with_world(|w| {
        w.run("BEGIN", &[]);
        for i in 0..1002 {
            let at = NOW + f64::from(i) * 100.0;
            let processed = if i % 3 == 0 { 1.0 } else { 0.0 };
            w.run(
                INSERT_ROW,
                &[uuid().as_str().into(), at.into(), processed.into()],
            );
        }
        w.run("COMMIT", &[]);
        let plan = w.all(
            "EXPLAIN QUERY PLAN SELECT * FROM observations WHERE processed = 0 ORDER BY timestamp ASC LIMIT ?",
            &[10.0.into()],
        );
        assert!(
            plan.iter().any(|step| {
                text(step, "detail").contains("idx_observations_processed_timestamp")
            })
        );
    });
}

// ─── Error Pattern Operations ────────────────────────────────────────────────

fn error_pattern(category: &str) -> sb_contracts::learning::types::ErrorPattern {
    records::error_pattern(
        &json::parse(&format!(
            r#"{{"id":"{}","name":"Test Pattern","category":"{category}","codePattern":"CS0246",
        "messagePattern":"The type or namespace name could not be found","filePatterns":[".cs"],
        "occurrenceCount":1,"firstSeen":{NOW},"lastSeen":{NOW}}}"#,
            uuid()
        ))
        .unwrap(),
    )
}

const PATTERNS: &str = "SELECT * FROM error_patterns";

#[test]
fn should_create_error_patterns() {
    with_world(|w| {
        w.storage
            .upsert_error_pattern(&error_pattern("missing_type"))
            .unwrap();
        assert!(!w.all(PATTERNS, &[]).is_empty());
    });
}

#[test]
fn should_increment_occurrence_count_for_existing_patterns() {
    with_world(|w| {
        let p = error_pattern("missing_type");
        w.storage.upsert_error_pattern(&p).unwrap();
        w.storage.upsert_error_pattern(&p).unwrap();
        let rows = w.all(PATTERNS, &[]);
        assert!(number(&rows[0], "occurrence_count") > 1.0);
    });
}

// The filter of `getErrorPatterns` is its own query; what is left of the case is that each
// category is stored as given. Both share a message, so the second only counts.
#[test]
fn should_filter_patterns_by_category() {
    with_world(|w| {
        w.storage
            .upsert_error_pattern(&error_pattern("missing_type"))
            .unwrap();
        w.storage
            .upsert_error_pattern(&error_pattern("syntax"))
            .unwrap();
        let rows = w.all(
            "SELECT * FROM error_patterns WHERE category = ?",
            &["missing_type".into()],
        );
        assert!(rows.iter().all(|r| text(r, "category") == "missing_type"));
        assert_eq!(rows.len(), 1);
    });
}

// ─── Statistics ──────────────────────────────────────────────────────────────

#[test]
fn should_return_accurate_statistics() {
    with_world(|w| {
        let stats = w.storage.get_stats().unwrap();
        assert_eq!(stats, LearningStats::default());
    });
}

#[test]
fn should_update_stats_after_creating_data() {
    with_world(|w| {
        let before = w.storage.get_stats().unwrap().instinct_count;
        w.storage
            .create_instinct(&instinct(r#"{"contextConditions":[]}"#), None)
            .unwrap();
        assert_eq!(w.storage.get_stats().unwrap().instinct_count, before + 1.0);
    });
}

// ─── Schema Migration ────────────────────────────────────────────────────────

#[test]
fn should_not_error_when_initialize_is_called_twice_idempotent_migration() {
    with_world(|w| w.storage.initialize().unwrap());
}

/// How many descriptors this process holds on `file`; 0 where that cannot be seen (no `/proc`),
/// as in the original's helper.
fn open_descriptors_on(file: &str) -> usize {
    let Ok(entries) = std::fs::read_dir("/proc/self/fd") else {
        return 0;
    };
    let target = std::fs::canonicalize(file).unwrap();
    entries
        .filter_map(|e| std::fs::read_link(e.ok()?.path()).ok())
        .filter(|link| *link == target)
        .count()
}

#[test]
fn does_not_leak_the_replaced_connection_when_initialize_is_called_twice() {
    with_world(|w| {
        let path = w.path();
        let once = open_descriptors_on(&path);
        w.storage.initialize().unwrap();
        assert_eq!(open_descriptors_on(&path), once);
        w.storage.close().unwrap();
        assert_eq!(open_descriptors_on(&path), 0);
    });
}

#[test]
fn should_have_embedding_column_in_instincts_table_after_initialize() {
    with_world(|w| {
        let i = instinct(r#"{"confidence":0.7,"embedding":[0.1,0.2,0.3]}"#);
        w.storage.create_instinct(&i, None).unwrap();
        let got = w.storage.get_instinct(&i.id).unwrap().unwrap();
        assert_eq!(got.embedding, Some(vec![0.1, 0.2, 0.3]));
    });
}

// ─── Bayesian schema migration ───────────────────────────────────────────────

#[test]
fn should_add_bayesian_alpha_bayesian_beta_cooling_started_at_cooling_failures_columns() {
    with_world(|w| {
        let i = instinct(r#"{"bayesianAlpha":6,"bayesianBeta":3}"#);
        w.storage.create_instinct(&i, None).unwrap();
        let got = w.storage.get_instinct(&i.id).unwrap().unwrap();
        assert_eq!(got.bayesian_alpha, Some(6.0));
        assert_eq!(got.bayesian_beta, Some(3.0));
    });
}

#[test]
fn should_accept_permanent_in_check_constraint() {
    with_world(|w| {
        let i = instinct(r#"{"status":"permanent","confidence":0.96}"#);
        w.storage.create_instinct(&i, None).unwrap();
        let got = w.storage.get_instinct(&i.id).unwrap().unwrap();
        assert_eq!(got.status.as_str(), "permanent");
    });
}

fn entry(id: &str, from: &str, to: &str, reason: &str, at: f64) -> LifecycleEntry {
    LifecycleEntry {
        instinct_id: id.to_owned(),
        from_status: from.into(),
        to_status: to.into(),
        reason: reason.into(),
        confidence_at_transition: 0.96,
        bayesian_alpha: 28.5,
        bayesian_beta: 2.5,
        observation_count: 30.0,
        timestamp: at,
    }
}

fn logs_of(s: &LearningStorage, id: &str) -> Vec<LifecycleEntry> {
    s.get_lifecycle_logs(&LifecycleFilter {
        instinct_id: Some(id.to_owned()),
        ..Default::default()
    })
    .unwrap()
}

#[test]
fn should_create_instinct_lifecycle_log_table_with_correct_schema() {
    with_world(|w| {
        let written = entry(
            "instinct_test_123",
            "active",
            "permanent",
            "High confidence after 30 observations",
            NOW,
        );
        w.storage.write_lifecycle_log(&written).unwrap();
        assert_eq!(logs_of(&w.storage, "instinct_test_123"), [written]);
    });
}

fn counted(s: &LearningStorage, weeks: f64, event: &str) -> Option<f64> {
    s.get_weekly_counters(Some(weeks))
        .unwrap()
        .into_iter()
        .find(|c| c.event_type == event)
        .map(|c| c.count)
}

#[test]
fn should_create_instinct_weekly_counters_table_with_correct_schema() {
    with_world(|w| {
        let s = &w.storage;
        s.increment_weekly_counter(WeeklyEvent::Promoted).unwrap();
        s.increment_weekly_counter(WeeklyEvent::Promoted).unwrap();
        s.increment_weekly_counter(WeeklyEvent::Deprecated).unwrap();
        assert_eq!(counted(s, 1.0, "promoted"), Some(2.0));
        assert_eq!(counted(s, 1.0, "deprecated"), Some(1.0));
    });
}

#[test]
fn should_write_and_read_lifecycle_log_entries() {
    with_world(|w| {
        let s = &w.storage;
        s.write_lifecycle_log(&entry(
            "instinct_a",
            "proposed",
            "active",
            "r1",
            NOW - 1000.0,
        ))
        .unwrap();
        s.write_lifecycle_log(&entry("instinct_a", "active", "permanent", "r2", NOW))
            .unwrap();
        assert_eq!(logs_of(s, "instinct_a").len(), 2);
    });
}

#[test]
fn should_increment_and_query_weekly_counters() {
    with_world(|w| {
        let s = &w.storage;
        s.increment_weekly_counter(WeeklyEvent::CoolingStarted)
            .unwrap();
        s.increment_weekly_counter(WeeklyEvent::CoolingStarted)
            .unwrap();
        s.increment_weekly_counter(WeeklyEvent::CoolingRecovered)
            .unwrap();
        assert_eq!(counted(s, 4.0, "cooling_started"), Some(2.0));
    });
}

#[test]
fn should_preserve_existing_instincts_during_check_constraint_migration() {
    with_world(|w| {
        let made: Vec<_> = ["proposed", "active", "deprecated", "evolved"]
            .iter()
            .map(|status| {
                instinct(&format!(
                    r#"{{"name":"{status} instinct","status":"{status}"}}"#
                ))
            })
            .collect();
        for i in &made {
            w.storage.create_instinct(i, None).unwrap();
        }
        w.storage.close().unwrap();
        w.storage = w.open();
        for i in &made {
            let got = w.storage.get_instinct(&i.id).unwrap().unwrap();
            assert_eq!(got.status, i.status);
            assert_eq!(got.name, i.name);
        }
    });
}

// ─── Phase 9 -- tool_chain type and getTrajectories ──────────────────────────

#[test]
fn should_accept_type_tool_chain_in_create_instinct_check_constraint() {
    with_world(|w| {
        let i = instinct(r#"{"type":"tool_chain","triggerPattern":"file_read->file_write"}"#);
        w.storage.create_instinct(&i, None).unwrap();
        let got = w.storage.get_instinct(&i.id).unwrap().unwrap();
        assert_eq!(got.r#type.as_str(), "tool_chain");
    });
}

#[test]
fn should_filter_instincts_by_type_tool_chain() {
    with_world(|w| {
        let chain = instinct(r#"{"type":"tool_chain","status":"active"}"#);
        let other = instinct(r#"{"status":"active"}"#);
        w.storage.create_instinct(&chain, None).unwrap();
        w.storage.create_instinct(&other, None).unwrap();
        let got = w
            .storage
            .get_instincts(&InstinctFilter {
                r#type: Some("tool_chain".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].r#type.as_str(), "tool_chain");
        assert_eq!(got[0].id, chain.id);
    });
}

fn at(created: f64) -> sb_contracts::learning::types::Trajectory {
    trajectory(&format!(r#"{{"steps":[],"createdAt":{created}}}"#))
}

fn created(s: &LearningStorage, since: Option<f64>, limit: Option<f64>) -> Vec<f64> {
    s.get_trajectories(&TrajectoryQuery { since, limit })
        .unwrap()
        .into_iter()
        .map(|t| t.created_at)
        .collect()
}

#[test]
fn should_return_trajectories_filtered_by_since_timestamp() {
    with_world(|w| {
        let older = at(NOW - 10_000.0);
        let newer = at(NOW);
        create_trajectory_now(&w.storage, older);
        create_trajectory_now(&w.storage, newer.clone());
        let got = w
            .storage
            .get_trajectories(&TrajectoryQuery {
                since: Some(NOW - 5000.0),
                limit: None,
            })
            .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, newer.id);
    });
}

#[test]
fn should_return_trajectories_limited_by_count() {
    with_world(|w| {
        for i in 0..5 {
            create_trajectory_now(&w.storage, at(NOW + f64::from(i)));
        }
        assert_eq!(created(&w.storage, None, Some(3.0)).len(), 3);
    });
}

#[test]
fn should_return_trajectories_combining_since_and_limit() {
    with_world(|w| {
        for i in 0..5 {
            create_trajectory_now(&w.storage, at(NOW + f64::from(i) * 1000.0));
        }
        let got = created(&w.storage, Some(NOW + 2000.0), Some(2.0));
        assert!(got.len() <= 2);
        assert!(got.iter().all(|c| *c >= NOW + 2000.0));
    });
}

#[test]
fn should_return_all_trajectories_ordered_by_created_at_desc_when_no_options() {
    with_world(|w| {
        for i in 0..3 {
            create_trajectory_now(&w.storage, at(NOW + f64::from(i) * 1000.0));
        }
        let got = created(&w.storage, None, None);
        assert_eq!(got.len(), 3);
        assert!(got[0] >= got[1] && got[1] >= got[2]);
    });
}

// ─── Migrations ──────────────────────────────────────────────────────────────

const LEGACY: &str = "
  CREATE TABLE instincts (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    type TEXT NOT NULL CHECK(type IN ('error_fix', 'tool_usage', 'correction', 'verification', 'optimization')),
    status TEXT NOT NULL DEFAULT 'proposed' CHECK(status IN ('proposed', 'active', 'deprecated', 'evolved')),
    confidence REAL NOT NULL DEFAULT 0.0 CHECK(confidence >= 0.0 AND confidence <= 1.0),
    trigger_pattern TEXT NOT NULL,
    action TEXT NOT NULL,
    context_conditions TEXT NOT NULL,
    stats TEXT NOT NULL,
    embedding TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    evolved_to TEXT
  );
  CREATE TABLE trajectories (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    task_description TEXT NOT NULL,
    steps TEXT NOT NULL,
    outcome TEXT NOT NULL,
    applied_instinct_ids TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    processed INTEGER NOT NULL DEFAULT 0
  );
  CREATE TABLE trajectory_instincts (
    trajectory_id TEXT NOT NULL,
    instinct_id TEXT NOT NULL,
    PRIMARY KEY (trajectory_id, instinct_id),
    FOREIGN KEY (trajectory_id) REFERENCES trajectories(id) ON DELETE CASCADE,
    FOREIGN KEY (instinct_id) REFERENCES instincts(id) ON DELETE CASCADE
  ) WITHOUT ROWID;
  INSERT INTO instincts VALUES ('instinct-1', 'Legacy instinct', 'error_fix', 'active', 0.7, 'legacy', 'fix', '[]',
    '{\"timesSuggested\":1,\"timesApplied\":1,\"timesFailed\":0,\"successRate\":1}', NULL, 100, 100, NULL);
  INSERT INTO trajectories VALUES ('trajectory-1', 'session-1', 'Legacy task', '[]',
    '{\"success\":true,\"totalSteps\":0,\"hadErrors\":false,\"errorCount\":0,\"durationMs\":1}', '[\"instinct-1\"]', 100, 0);
  INSERT INTO trajectory_instincts VALUES ('trajectory-1', 'instinct-1');
";

#[test]
fn preserves_trajectory_instincts_links_while_recreating_instincts_constraints() {
    with_world(|w| {
        let path = w.dir.join("legacy-learning.db");
        let legacy = w.db.open(&path).unwrap();
        w.db.with(&legacy, |c| sb_sqlite::exec(c, LEGACY)).unwrap();
        w.db.close(&legacy).unwrap();

        let migrated = LearningStorage::with_strada_home(w.db.clone(), path, w.dir.join("home"));
        migrated.initialize().unwrap();
        let (db, handle) = migrated.get_database().unwrap();
        let links = db
            .with(&handle, |c| {
                sb_sqlite::all(
                    c,
                    "SELECT COUNT(*) AS count FROM trajectory_instincts WHERE trajectory_id = 'trajectory-1' AND instinct_id = 'instinct-1'",
                    &[],
                )
            })
            .unwrap();
        assert_eq!(number(&links[0], "count"), 1.0);
        let t = migrated.get_trajectory("trajectory-1").unwrap().unwrap();
        assert_eq!(t.applied_instinct_ids, ["instinct-1"]);
        let i = migrated.get_instinct("instinct-1").unwrap().unwrap();
        assert_eq!(i.name.to_string_lossy(), "Legacy instinct");
        migrated.close().unwrap();
    });
}

// ─── Learning Pipeline v2 Schema Migrations ──────────────────────────────────

#[test]
fn should_have_factor_column_defaults_after_instinct_creation() {
    with_world(|w| {
        let i = instinct("{}");
        w.storage.create_instinct(&i, None).unwrap();
        let rows = w.all(
            "SELECT factor_recency, factor_consistency, factor_scope_breadth, factor_user_validation, factor_cross_session, trust_level, seed FROM instincts WHERE id = ?",
            &[i.id.as_str().into()],
        );
        let row = &rows[0];
        assert_eq!(number(row, "factor_recency"), 0.5);
        assert_eq!(number(row, "factor_consistency"), 0.5);
        assert_eq!(number(row, "factor_scope_breadth"), 0.0);
        assert_eq!(number(row, "factor_user_validation"), 0.5);
        assert_eq!(number(row, "factor_cross_session"), 0.0);
        assert_eq!(text(row, "trust_level"), "new");
        assert_eq!(number(row, "seed"), 0.0);
    });
}

// The factor members are not ported; the two members written beside them are.
#[test]
fn should_round_trip_factor_fields_through_row_to_instinct() {
    with_world(|w| {
        let i = instinct(r#"{"trustLevel":"warn_enabled","seed":true}"#);
        w.storage.create_instinct(&i, None).unwrap();
        let got = w.storage.get_instinct(&i.id).unwrap().unwrap();
        assert_eq!(
            got.trust_level.as_ref().map(TrustLevel::as_str),
            Some("warn_enabled")
        );
        assert_eq!(got.seed, Some(true));
    });
}

#[test]
fn should_accept_new_instinct_types_error_pattern_workflow_pattern_user_teaching_seed() {
    with_world(|w| {
        for kind in ["error_pattern", "workflow_pattern", "user_teaching", "seed"] {
            let i = instinct(&format!(r#"{{"type":"{kind}"}}"#));
            w.storage.create_instinct(&i, None).unwrap();
            let got = w.storage.get_instinct(&i.id).unwrap().unwrap();
            assert_eq!(got.r#type.as_str(), kind);
        }
    });
}

#[test]
fn should_store_and_retrieve_feedback_records() {
    with_world(|w| {
        let record = FeedbackRecord {
            id: uuid(),
            r#type: "thumbs_up".to_owned(),
            user_id: Some("user-123".to_owned()),
            instinct_ids: Some(r#"["instinct_abc","instinct_def"]"#.into()),
            content: Some("Great suggestion!".into()),
            scope_type: Some("project".to_owned()),
            source: Some("reaction".to_owned()),
            created_at: NOW,
        };
        w.storage.store_feedback(&record).unwrap();
        assert_eq!(
            w.storage.get_feedback_by_instinct("instinct_abc").unwrap(),
            [record]
        );
    });
}

#[test]
fn should_return_empty_array_for_feedback_with_no_matching_instinct() {
    with_world(|w| {
        let got = w.storage.get_feedback_by_instinct("non_existent_instinct");
        assert!(got.unwrap().is_empty());
    });
}

fn intervention(
    instinct_id: &str,
    tool: &str,
    tier: &str,
    action: &str,
    user: Option<&str>,
) -> Intervention {
    Intervention {
        id: uuid(),
        instinct_id: instinct_id.to_owned(),
        tool_name: tool.to_owned(),
        tier: tier.to_owned(),
        action_taken: action.into(),
        user_id: user.map(str::to_owned),
        created_at: NOW,
    }
}

#[test]
fn should_store_and_retrieve_intervention_log_entries() {
    with_world(|w| {
        let written = intervention(
            "instinct_test",
            "dotnet_build",
            "suggest",
            "Suggested fix for CS0246",
            Some("user-456"),
        );
        w.storage.log_intervention(&written).unwrap();
        let got = w.storage.get_intervention_logs(Some("instinct_test"), None);
        assert_eq!(got.unwrap(), [written]);
    });
}

#[test]
fn should_return_all_intervention_logs_when_no_instinct_id_filter() {
    with_world(|w| {
        let s = &w.storage;
        s.log_intervention(&intervention(
            "instinct_a",
            "tool_1",
            "passive",
            "action_1",
            None,
        ))
        .unwrap();
        s.log_intervention(&intervention(
            "instinct_b",
            "tool_2",
            "warn",
            "action_2",
            None,
        ))
        .unwrap();
        assert_eq!(s.get_intervention_logs(None, None).unwrap().len(), 2);
    });
}

#[test]
fn excludes_session_hit_dedup_rows_from_get_instinct_scope_count() {
    with_world(|w| {
        let i = instinct("{}");
        let s = &w.storage;
        s.create_instinct(&i, None).unwrap();
        s.add_instinct_scope(&i.id, "/proj/a").unwrap();
        s.add_instinct_scope(&i.id, "/proj/b").unwrap();
        s.increment_cross_session_hit_count(&i.id, "session-1")
            .unwrap();
        s.increment_cross_session_hit_count(&i.id, "session-2")
            .unwrap();
        assert_eq!(s.get_instinct_scope_count(&i.id).unwrap(), 2.0);
    });
}

#[test]
fn should_add_and_retrieve_instinct_scopes_with_v2_fields() {
    with_world(|w| {
        let i = instinct("{}");
        let s = &w.storage;
        s.create_instinct(&i, None).unwrap();
        s.add_instinct_scope_v2(&i.id, "/project/a", Some("project"), Some("user-1"))
            .unwrap();
        s.add_instinct_scope_v2(&i.id, "*", Some("global"), None)
            .unwrap();
        let scopes = s.get_instinct_scopes(&i.id).unwrap();
        assert_eq!(scopes.len(), 2);
        let at = |path: &str| scopes.iter().find(|r| r.project_path == path).unwrap();
        assert_eq!(at("/project/a").scope_type.as_deref(), Some("project"));
        assert_eq!(at("/project/a").user_id.as_deref(), Some("user-1"));
        assert_eq!(at("*").scope_type.as_deref(), Some("global"));
        assert_eq!(at("*").user_id, None);
    });
}

#[test]
fn should_count_instincts_correctly() {
    with_world(|w| {
        assert_eq!(w.storage.count_instincts().unwrap(), 0.0);
        for _ in 0..3 {
            w.storage.create_instinct(&instinct("{}"), None).unwrap();
        }
        assert_eq!(w.storage.count_instincts().unwrap(), 3.0);
    });
}

#[test]
fn should_delete_lowest_confidence_instincts() {
    with_world(|w| {
        let made = [0.1, 0.5, 0.9].map(|c| instinct(&format!(r#"{{"confidence":{c}}}"#)));
        let s = &w.storage;
        for i in &made {
            s.create_instinct(i, None).unwrap();
        }
        s.delete_lowest_confidence_instincts("proposed", 1.0, None)
            .unwrap();
        assert_eq!(s.count_instincts().unwrap(), 2.0);
        assert!(s.get_instinct(&made[0].id).unwrap().is_none());
        assert!(s.get_instinct(&made[1].id).unwrap().is_some());
        assert!(s.get_instinct(&made[2].id).unwrap().is_some());
    });
}

#[test]
fn should_get_instinct_by_trigger_pattern() {
    with_world(|w| {
        let i = instinct("{}");
        let s = &w.storage;
        s.create_instinct(&i, None).unwrap();
        let found = s.get_instinct_by_pattern(&"CS0246".into(), None).unwrap();
        assert_eq!(found.map(|f| f.id), Some(i.id));
        let none = s.get_instinct_by_pattern(&"non_existent_pattern".into(), None);
        assert!(none.unwrap().is_none());
    });
}

// `getInstinctsByScope` is not ported: the scope row that it read is read directly.
#[test]
fn should_get_instincts_by_scope() {
    with_world(|w| {
        let i = instinct("{}");
        let s = &w.storage;
        s.create_instinct(&i, None).unwrap();
        s.add_instinct_scope_v2(&i.id, "/my/project", Some("project"), Some("user-1"))
            .unwrap();
        let scopes = s.get_instinct_scopes(&i.id).unwrap();
        assert_eq!(scopes.len(), 1);
        assert_eq!(scopes[0].project_path, "/my/project");
        assert_eq!(scopes[0].user_id.as_deref(), Some("user-1"));
        let found = s.get_instinct_by_pattern(&"CS0246".into(), Some("project"));
        assert_eq!(found.unwrap().map(|f| f.id), Some(i.id));
        let global = s.get_instinct_by_pattern(&"CS0246".into(), Some("global"));
        assert!(global.unwrap().is_none());
        assert_eq!(
            s.get_instinct(&scopes[0].instinct_id)
                .unwrap()
                .unwrap()
                .scope_type
                .as_ref()
                .map(ScopeType::as_str),
            Some("project")
        );
    });
}

#[test]
fn should_preserve_factor_fields_through_update_instinct() {
    with_world(|w| {
        let mut i = instinct(r#"{"trustLevel":"suggest_only","seed":true}"#);
        w.storage.create_instinct(&i, None).unwrap();
        i.confidence = 0.8;
        i.trust_level = Some("auto_enabled".into());
        w.storage.update_instinct(&i).unwrap();
        let got = w.storage.get_instinct(&i.id).unwrap().unwrap();
        assert_eq!(
            got.trust_level.as_ref().map(TrustLevel::as_str),
            Some("auto_enabled")
        );
        assert_eq!(got.seed, Some(true));
        // The factor columns keep what the database gave them.
        let rows = w.all(
            "SELECT factor_recency, factor_consistency FROM instincts",
            &[],
        );
        assert_eq!(number(&rows[0], "factor_recency"), 0.5);
        assert_eq!(number(&rows[0], "factor_consistency"), 0.5);
    });
}

// ─── Secret sanitization (write paths) ───────────────────────────────────────

/// Built from two parts, as `fakeKey` does: no line holds a provider's key shape.
fn leaked_key() -> String {
    format!(
        "{}{}",
        "sk-proj-", "abc123DEF456ghi789JKL012mno345PQR678stu901VWX234"
    )
}

fn column(w: &World, sql: &str) -> Vec<String> {
    let rows = w.all(sql, &[]);
    rows[0]
        .iter()
        .map(|(k, _)| text(&rows[0], &k.to_string_lossy()))
        .collect()
}

#[test]
fn redacts_api_keys_from_observation_input_output_correction_on_immediate_write() {
    with_world(|w| {
        let key = leaked_key();
        record_observation_now(
            &w.storage,
            observation(&format!(
                r#"{{"input":{{"prompt":"Use {key} for auth"}},"output":"Response mentions {key} leaking again","correction":"Do not pass {key} via prompt"}}"#
            )),
        );
        let stored = column(w, "SELECT input, output, correction FROM observations");
        assert!(stored.iter().all(|text| !text.contains(&key)));
        assert!(stored[1].contains("[REDACTED"));
    });
}

#[test]
fn redacts_api_keys_from_batched_observations() {
    with_world(|w| {
        let key = leaked_key();
        w.storage
            .record_observation(observation(&format!(
                r#"{{"input":{{"prompt":"Another leak: {key}"}},"output":"raw {key} appears in output"}}"#
            )))
            .unwrap();
        w.storage.flush().unwrap();
        let stored = column(w, "SELECT input, output FROM observations");
        assert!(stored.iter().all(|text| !text.contains(&key)));
    });
}

#[test]
fn redacts_api_keys_from_trajectory_task_description_and_steps() {
    with_world(|w| {
        let key = leaked_key();
        create_trajectory_now(
            &w.storage,
            trajectory(&format!(
                r#"{{"taskDescription":"Build with key {key} leaked",
                "steps":[{{"stepNumber":1,"toolName":"provider_chat","input":{{"prompt":"{key}"}},"output":"fail: {key}","isError":true,"timestamp":{NOW}}}],
                "outcome":{{"success":false,"totalSteps":1,"hadErrors":true,"errorCount":1,"durationMs":100,"errorSummary":"provider rejected {key}"}}}}"#
            )),
        );
        let stored = column(
            w,
            "SELECT task_description, steps, outcome FROM trajectories",
        );
        assert!(stored.iter().all(|text| !text.contains(&key)));
        assert!(stored[0].contains("[REDACTED"));
    });
}

#[test]
fn redacts_api_keys_from_verdict_feedback() {
    with_world(|w| {
        let key = leaked_key();
        let t = trajectory(r#"{"steps":[]}"#);
        create_trajectory_now(&w.storage, t.clone());
        let mut v = verdict("v1", &t.id, "self", 0.5, NOW);
        v.feedback = Some(format!("observed leaked key: {key}").into());
        w.storage.record_verdict(&v).unwrap();
        let stored = column(w, "SELECT feedback FROM verdicts");
        assert!(!stored[0].contains(&key));
        assert!(stored[0].contains("[REDACTED"));
    });
}

#[test]
fn does_not_mutate_non_sensitive_ids_or_session_id_fields() {
    with_world(|w| {
        let o = observation(r#"{"sessionId":"sess-keep-me","toolName":"tool_a"}"#);
        record_observation_now(&w.storage, o.clone());
        let stored = column(w, "SELECT id, session_id, tool_name FROM observations");
        assert_eq!(stored, [o.id.as_str(), "sess-keep-me", "tool_a"]);
    });
}

// ─── Stored JSON round-trips through redaction (SEC-3) ───────────────────────

fn big_output() -> String {
    "public class Player : MonoBehaviour { }\n".repeat(500)
}

fn big_trajectory() -> sb_contracts::learning::types::Trajectory {
    let output = json::stringify(&Value::from(big_output().as_str())).unwrap();
    trajectory(&format!(
        r#"{{"sessionId":"session-big","steps":[{{"stepNumber":1,"toolName":"file_read","input":{{"path":"Assets/Player.cs"}},"output":{output},"isError":false,"timestamp":{NOW}}}]}}"#
    ))
}

#[test]
fn reads_back_a_trajectory_whose_steps_serialize_past_8_kb_untruncated() {
    with_world(|w| {
        let t = big_trajectory();
        create_trajectory_now(&w.storage, t.clone());
        let unprocessed = w.storage.get_unprocessed_trajectories(Some(10.0)).unwrap();
        assert_eq!(unprocessed.len(), 1);
        assert_eq!(
            unprocessed[0].steps[0].read_from.get("output"),
            Some(&Value::from(big_output().as_str()))
        );
        let got = w.storage.get_trajectory(&t.id).unwrap().unwrap();
        assert_eq!(got.steps.len(), 1);
    });
}

#[test]
fn keeps_an_observation_input_valid_json_when_a_value_is_redacted() {
    with_world(|w| {
        let content = json::stringify(&Value::from(big_output().as_str())).unwrap();
        record_observation_now(
            &w.storage,
            observation(&format!(
                r#"{{"input":{{"token":"abcdefghijklmnopqrstuvwxyz","content":{content}}}}}"#
            )),
        );
        let read = w.storage.get_unprocessed_observations(Some(10.0)).unwrap();
        let input = read[0].input.as_ref().unwrap();
        let token = input
            .get("token")
            .and_then(Value::as_str)
            .unwrap()
            .to_string_lossy();
        assert_ne!(token, "abcdefghijklmnopqrstuvwxyz");
        assert!(token.contains("REDACTED"));
        assert_eq!(
            input.get("content"),
            Some(&Value::from(big_output().as_str()))
        );
    });
}

#[test]
fn quarantines_an_unreadable_row_instead_of_failing_the_batch_on_it_forever() {
    with_world(|w| {
        let good = big_trajectory();
        create_trajectory_now(&w.storage, good.clone());
        w.run(
            "INSERT INTO trajectories (id, session_id, task_description, steps, outcome, applied_instinct_ids, created_at, processed)
             VALUES ('traj-damaged', 'session-big', 'damaged', ?, '{}', '[]', 1, 0)",
            &["[{\"output\":\"cut\n... (truncated)".into()],
        );
        let ids = |found: Vec<sb_contracts::learning::types::Trajectory>| {
            found.into_iter().map(|t| t.id).collect::<Vec<_>>()
        };
        let s = &w.storage;
        let first = s.get_unprocessed_trajectories(Some(10.0)).unwrap();
        assert_eq!(ids(first), std::slice::from_ref(&good.id));
        assert!(s.get_trajectory("traj-damaged").unwrap().is_none());
        let all = s
            .get_trajectories(&TrajectoryQuery {
                since: None,
                limit: None,
            })
            .unwrap();
        assert_eq!(ids(all), std::slice::from_ref(&good.id));
        s.mark_trajectories_processed(&[good.id]).unwrap();
        assert!(
            s.get_unprocessed_trajectories(Some(10.0))
                .unwrap()
                .is_empty()
        );
        let kept = w.all(
            "SELECT processed FROM trajectories WHERE id = 'traj-damaged'",
            &[],
        );
        assert_eq!(number(&kept[0], "processed"), 1.0);
    });
}

#[test]
fn quarantines_an_unreadable_observation_row() {
    with_world(|w| {
        w.run(
            "INSERT INTO observations (id, type, session_id, tool_name, input, timestamp, processed)
             VALUES ('obs-damaged', 'tool_use', 's', 'file_write', ?, 1, 0)",
            &["{\"content\":\"cut".into()],
        );
        assert!(
            w.storage
                .get_unprocessed_observations(Some(10.0))
                .unwrap()
                .is_empty()
        );
        let kept = w.all(
            "SELECT processed FROM observations WHERE id = 'obs-damaged'",
            &[],
        );
        assert_eq!(number(&kept[0], "processed"), 1.0);
    });
}

// ─── The status CHECK migration accepts 'quarantined' ────────────────────────

#[test]
fn migrates_a_database_whose_status_check_predates_quarantined_keeping_its_rows() {
    with_world(|w| {
        let kept = instinct(r#"{"id":"instinct_legacy","status":"permanent","confidence":0.97}"#);
        w.storage
            .create_instinct(&kept, Some("/projects/legacy"))
            .unwrap();
        w.storage.close().unwrap();

        // The table rewound to the CHECK without 'quarantined', with every column and row.
        let raw = w.db.open(&w.path()).unwrap();
        w.db.with(&raw, |c| {
            let rows = sb_sqlite::all(
                c,
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='instincts'",
                &[],
            )?;
            let create = text(&rows[0], "sql");
            assert!(create.contains("'quarantined'"));
            let legacy = create
                .replacen("instincts", "instincts_legacy", 1)
                .replace(", 'quarantined'", "");
            sb_sqlite::exec(c, "PRAGMA foreign_keys = OFF")?;
            sb_sqlite::exec(c, &legacy)?;
            sb_sqlite::exec(
                c,
                "INSERT INTO instincts_legacy SELECT * FROM instincts;
                 DROP TABLE instincts;
                 ALTER TABLE instincts_legacy RENAME TO instincts",
            )?;
            let refused = sb_sqlite::run(
                c,
                "UPDATE instincts SET status = 'quarantined' WHERE id = 'instinct_legacy'",
                &[],
            );
            assert!(refused.is_err());
            Ok(())
        })
        .unwrap();
        w.db.close(&raw).unwrap();

        w.storage = w.open();
        let mut survivor = w.storage.get_instinct("instinct_legacy").unwrap().unwrap();
        assert!((survivor.confidence - 0.97).abs() < 5e-6);
        survivor.status = "quarantined".into();
        w.storage.update_instinct(&survivor).unwrap();
        let got = w.storage.get_instinct("instinct_legacy").unwrap().unwrap();
        assert_eq!(got.status.as_str(), "quarantined");
    });
}
