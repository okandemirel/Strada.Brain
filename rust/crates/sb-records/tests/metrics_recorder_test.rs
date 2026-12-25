//! Counterparts of `src/metrics/metrics-recorder.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, Once, PoisonError};

use common::TempDir;
use sb_contracts::agents::agent_state::AgentPhase;
use sb_js::json::Value;
use sb_records::metrics::metrics_recorder::{
    MetricsRecorder, MetricsWriter, Retrieval, TaskEnd, TaskStart,
};
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_records::metrics::metrics_types::{
    CompletionStatus, MetricsFilter, RetrievalMetric, TaskMetric, TaskType,
};
use sb_records::store_error::StoreError;

/// The mock storage: it keeps what it was asked to record.
#[derive(Default)]
struct Mock {
    tasks: RefCell<Vec<TaskMetric>>,
}

impl MetricsWriter for Mock {
    fn record_task_metric(&self, metric: &TaskMetric) -> Result<(), StoreError> {
        self.tasks.borrow_mut().push(metric.clone());
        Ok(())
    }

    fn record_retrieval_metric(&self, _: &RetrievalMetric) -> Result<(), StoreError> {
        Ok(())
    }
}

fn mocked() -> (Rc<Mock>, MetricsRecorder) {
    let mock = Rc::new(Mock::default());
    (mock.clone(), MetricsRecorder::new(mock))
}

fn task(session: &str, description: &str, task_type: TaskType) -> TaskStart {
    TaskStart {
        session_id: session.to_owned(),
        task_description: description.into(),
        task_type,
        parent_task_id: None,
        instinct_ids: None,
    }
}

fn build() -> TaskStart {
    task("chat_001", "Build project", TaskType::Interactive)
}

fn end(agent_phase: AgentPhase, iterations: f64, tool_call_count: f64) -> TaskEnd {
    TaskEnd {
        agent_phase,
        iterations,
        tool_call_count,
        hit_max_iterations: None,
        terminated_by_iteration_budget: Some(false),
    }
}

fn only(mock: &Mock) -> TaskMetric {
    let tasks = mock.tasks.borrow();
    assert_eq!(tasks.len(), 1);
    tasks[0].clone()
}

#[test]
fn should_return_a_unique_metric_id() {
    let (_, recorder) = mocked();
    let id1 = recorder.start_task(build());
    let id2 = recorder.start_task(task("chat_001", "Run tests", TaskType::Interactive));
    assert!(id1.starts_with("metric_"));
    assert!(id2.starts_with("metric_"));
    assert_ne!(id1, id2);
}

#[test]
fn should_accept_optional_instinct_ids() {
    let (_, recorder) = mocked();
    let id = recorder.start_task(TaskStart {
        instinct_ids: Some(vec!["inst_001".to_owned(), "inst_002".to_owned()]),
        ..build()
    });
    assert!(id.starts_with("metric_"));
}

#[test]
fn should_accept_optional_parent_task_id() {
    let (_, recorder) = mocked();
    let id = recorder.start_task(TaskStart {
        parent_task_id: Some("metric_parent".to_owned()),
        ..task("chat_001", "Subtask 1", TaskType::Subtask)
    });
    assert!(id.starts_with("metric_"));
}

#[test]
fn should_map_agent_phase_complete_to_success() {
    let (mock, recorder) = mocked();
    let id = recorder.start_task(build());
    recorder.end_task(&id, end(AgentPhase::Complete, 3.0, 5.0));
    assert_eq!(only(&mock).completion_status, CompletionStatus::Success);
}

#[test]
fn should_map_agent_phase_failed_to_failure() {
    let (mock, recorder) = mocked();
    let id = recorder.start_task(build());
    recorder.end_task(&id, end(AgentPhase::Failed, 2.0, 4.0));
    assert_eq!(only(&mock).completion_status, CompletionStatus::Failure);
}

#[test]
fn should_map_terminated_by_iteration_budget_to_partial() {
    let (mock, recorder) = mocked();
    let id = recorder.start_task(build());
    // `TaskEnd` has no iterationBudgetReached, continuedAfterBudget or epochCount: the
    // recorder reads none of them.
    recorder.end_task(
        &id,
        TaskEnd {
            terminated_by_iteration_budget: Some(true),
            ..end(AgentPhase::Executing, 50.0, 100.0)
        },
    );
    assert_eq!(only(&mock).completion_status, CompletionStatus::Partial);
}

#[test]
fn should_write_metric_with_correct_iterations_and_tool_count() {
    let (mock, recorder) = mocked();
    let id = recorder.start_task(build());
    recorder.end_task(&id, end(AgentPhase::Complete, 7.0, 15.0));
    let metric = only(&mock);
    assert_eq!(metric.paor_iterations, 7.0);
    assert_eq!(metric.tool_call_count, 15.0);
}

#[test]
fn should_pass_instinct_ids_from_start_task_to_the_recorded_metric() {
    let (mock, recorder) = mocked();
    let id = recorder.start_task(TaskStart {
        instinct_ids: Some(vec!["inst_001".to_owned(), "inst_002".to_owned()]),
        ..build()
    });
    recorder.end_task(&id, end(AgentPhase::Complete, 1.0, 2.0));
    let metric = only(&mock);
    assert_eq!(
        metric.instinct_ids,
        Value::Array(vec!["inst_001".into(), "inst_002".into()])
    );
    assert_eq!(metric.instinct_count, 2.0);
}

#[test]
fn should_pass_parent_task_id_from_start_task_to_the_recorded_metric() {
    let (mock, recorder) = mocked();
    let id = recorder.start_task(TaskStart {
        parent_task_id: Some("metric_parent".to_owned()),
        ..task("chat_001", "Subtask 1", TaskType::Subtask)
    });
    recorder.end_task(&id, end(AgentPhase::Complete, 1.0, 2.0));
    let metric = only(&mock);
    assert_eq!(metric.parent_task_id.as_deref(), Some("metric_parent"));
    assert_eq!(metric.task_type, TaskType::Subtask);
}

#[test]
fn should_compute_duration_ms_from_start_to_end() {
    let (mock, recorder) = mocked();
    let id = recorder.start_task(build());
    recorder.end_task(&id, end(AgentPhase::Complete, 1.0, 1.0));
    let metric = only(&mock);
    assert!(metric.duration_ms >= 0.0);
    assert!(metric.started_at <= metric.completed_at);
}

#[test]
fn should_be_safe_to_call_end_task_twice() {
    let (mock, recorder) = mocked();
    let id = recorder.start_task(build());
    recorder.end_task(&id, end(AgentPhase::Complete, 1.0, 1.0));
    recorder.end_task(&id, end(AgentPhase::Failed, 2.0, 5.0));
    assert_eq!(mock.tasks.borrow().len(), 1);
}

#[test]
fn should_be_safe_to_call_end_task_with_unknown_id() {
    let (mock, recorder) = mocked();
    recorder.end_task("metric_unknown", end(AgentPhase::Complete, 1.0, 1.0));
    assert!(mock.tasks.borrow().is_empty());
}

// ─── Against a real storage ──────────────────────────────────────────────────

/// The log is the process's: one test at a time reads it.
struct Warnings {
    before: usize,
    _held: MutexGuard<'static, ()>,
}

impl Warnings {
    fn watch() -> Self {
        static LOCK: Mutex<()> = Mutex::new(());
        static LOGGER: Once = Once::new();
        let held = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        // Only the lines held in memory are read; no file is left behind.
        LOGGER.call_once(|| {
            sb_log::create_logger("debug", "/dev/null").unwrap();
        });
        Warnings {
            before: Self::all().len(),
            _held: held,
        }
    }

    fn all() -> Vec<String> {
        sb_log::get_log_ring_buffer()
            .iter()
            .filter(|e| e.level == sb_log::Level::Warn)
            .map(|e| e.message.to_string_lossy())
            .collect()
    }

    /// The warnings since `watch`.
    fn said(&self) -> Vec<String> {
        Self::all().split_off(self.before)
    }
}

fn real(dir: &TempDir) -> Rc<MetricsStorage> {
    let storage = Rc::new(
        MetricsStorage::new(sb_sqlite::Db::spawn().unwrap(), dir.join("learning.db"))
            .with_strada_home(dir.join("home")),
    );
    storage.initialize().unwrap();
    storage
}

/// The original passes no `candidatesLoaded`, which binds as NULL; so does `NaN`.
fn retrieval(time: f64, scanned: f64, filtered: f64, returned: f64) -> Retrieval {
    Retrieval {
        retrieval_time_ms: time,
        candidates_loaded: f64::NAN,
        instincts_scanned: scanned,
        scope_filtered: filtered,
        insights_returned: returned,
    }
}

#[test]
fn persists_every_retrieval_field_and_leaves_the_task_aggregates_untouched() {
    let warnings = Warnings::watch();
    let dir = TempDir::new();
    let storage = real(&dir);
    let recorder = MetricsRecorder::new(storage.clone());
    recorder.record_retrieval_metrics(retrieval(42.0, 7.0, 2.0, 3.0));

    let rows = storage.get_retrieval_metrics(None).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].retrieval_time_ms, 42.0);
    assert_eq!(rows[0].instincts_scanned, 7.0);
    assert_eq!(rows[0].scope_filtered, 2.0);
    assert_eq!(rows[0].insights_returned, 3.0);
    assert!(rows[0].id.starts_with("retrieval_"));
    let aggregation = storage.get_retrieval_aggregation(None).unwrap();
    assert_eq!(aggregation.retrievals, 1.0);
    assert_eq!(aggregation.avg_retrieval_time_ms, 42.0);
    assert_eq!(aggregation.avg_insights_returned, 3.0);

    let everything = MetricsFilter::default();
    assert!(storage.get_task_metrics(&everything).unwrap().is_empty());
    assert_eq!(
        storage.get_aggregation(&everything).unwrap().total_tasks,
        0.0
    );
    assert_eq!(warnings.said(), Vec::<String>::new());
}

#[test]
fn logs_a_warning_once_when_the_write_fails() {
    let warnings = Warnings::watch();
    let dir = TempDir::new();
    let storage = real(&dir);
    storage.close().unwrap();
    let recorder = MetricsRecorder::new(storage);
    recorder.record_retrieval_metrics(retrieval(1.0, 0.0, 0.0, 0.0));
    recorder.record_retrieval_metrics(retrieval(1.0, 0.0, 0.0, 0.0));
    let said = warnings.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("NOT being recorded"));
}

#[test]
fn does_not_throw_into_the_caller_logs_once_and_settles_the_pending_entry() {
    let warnings = Warnings::watch();
    let dir = TempDir::new();
    let storage = real(&dir);
    let recorder = MetricsRecorder::new(storage.clone());
    let first = recorder.start_task(task("chat_1", "a", TaskType::Interactive));
    let second = recorder.start_task(task("chat_1", "b", TaskType::Interactive));
    storage.close().unwrap();

    let result = TaskEnd {
        terminated_by_iteration_budget: None,
        ..end(AgentPhase::Complete, 1.0, 0.0)
    };
    recorder.end_task(&first, result);
    recorder.end_task(&second, result);

    let said = warnings.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("NOT being recorded"));
    assert_eq!(recorder.pending_count(), 0);
}
