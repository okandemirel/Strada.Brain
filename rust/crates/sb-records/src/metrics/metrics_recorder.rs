//! `metrics/metrics-recorder.ts`: what the orchestrator records a task's metrics with.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::agents::agent_state::AgentPhase;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};

use crate::host::{date_now, random_uuid};
use crate::metrics::metrics_storage::MetricsStorage;
use crate::metrics::metrics_types::{CompletionStatus, RetrievalMetric, TaskMetric, TaskType};
use crate::store_error::StoreError;

/// The two writes the recorder makes of its storage.
pub trait MetricsWriter {
    fn record_task_metric(&self, metric: &TaskMetric) -> Result<(), StoreError>;
    fn record_retrieval_metric(&self, metric: &RetrievalMetric) -> Result<(), StoreError>;
}

impl MetricsWriter for MetricsStorage {
    fn record_task_metric(&self, metric: &TaskMetric) -> Result<(), StoreError> {
        MetricsStorage::record_task_metric(self, metric)
    }

    fn record_retrieval_metric(&self, metric: &RetrievalMetric) -> Result<(), StoreError> {
        MetricsStorage::record_retrieval_metric(self, metric)
    }
}

struct PendingTask {
    session_id: String,
    task_description: JsString,
    task_type: TaskType,
    parent_task_id: Option<String>,
    instinct_ids: Vec<String>,
    started_at: f64,
}

#[derive(Clone, Debug)]
pub struct TaskStart {
    pub session_id: String,
    pub task_description: JsString,
    pub task_type: TaskType,
    pub parent_task_id: Option<String>,
    pub instinct_ids: Option<Vec<String>>,
}

/// What a finished task reports; the fields the recorder reads.
#[derive(Clone, Copy, Debug)]
pub struct TaskEnd {
    pub agent_phase: AgentPhase,
    pub iterations: f64,
    pub tool_call_count: f64,
    pub hit_max_iterations: Option<bool>,
    pub terminated_by_iteration_budget: Option<bool>,
}

/// The counts of one retrieval.
#[derive(Clone, Copy, Debug)]
pub struct Retrieval {
    pub retrieval_time_ms: f64,
    pub candidates_loaded: f64,
    pub instincts_scanned: f64,
    pub scope_filtered: f64,
    pub insights_returned: f64,
}

/// Three states: a spent iteration budget is partial, whatever the phase.
fn completion_status(phase: AgentPhase, terminated_by_iteration_budget: bool) -> CompletionStatus {
    if terminated_by_iteration_budget {
        return CompletionStatus::Partial;
    }
    match phase {
        AgentPhase::Complete => CompletionStatus::Success,
        AgentPhase::Failed => CompletionStatus::Failure,
        _ => CompletionStatus::Partial,
    }
}

fn warn_once(logged: &Cell<bool>, message: &str, error: &StoreError) {
    if logged.replace(true) {
        return;
    }
    let mut meta = Meta::new();
    meta.insert("error", error.to_string());
    // A warning that cannot be written fails nothing here: its text is short.
    let _ = get_logger_safe().warn(message, Some(meta));
}

pub struct MetricsRecorder {
    storage: Rc<dyn MetricsWriter>,
    pending: RefCell<HashMap<String, PendingTask>>,
    retrieval_write_failure_logged: Cell<bool>,
    task_write_failure_logged: Cell<bool>,
}

impl MetricsRecorder {
    pub fn new(storage: Rc<dyn MetricsWriter>) -> Self {
        MetricsRecorder {
            storage,
            pending: RefCell::default(),
            retrieval_write_failure_logged: Cell::new(false),
            task_write_failure_logged: Cell::new(false),
        }
    }

    /// The tasks started and not yet ended.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn pending_count(&self) -> usize {
        self.pending.borrow().len()
    }

    /// Starts tracking a task; the metric id it returns ends it.
    pub fn start_task(&self, task: TaskStart) -> String {
        let id = format!("metric_{}", random_uuid());
        self.pending.borrow_mut().insert(
            id.clone(),
            PendingTask {
                session_id: task.session_id,
                task_description: task.task_description,
                task_type: task.task_type,
                parent_task_id: task.parent_task_id,
                instinct_ids: task.instinct_ids.unwrap_or_default(),
                started_at: date_now(),
            },
        );
        id
    }

    /// Records the final metric of a task. An unknown or already ended id is nothing, and a
    /// write that fails is logged once and never reaches the caller.
    pub fn end_task(&self, metric_id: &str, result: TaskEnd) {
        // The entry goes whether or not the write succeeds.
        let Some(task) = self.pending.borrow_mut().remove(metric_id) else {
            return;
        };
        let completed_at = date_now();
        let status = completion_status(
            result.agent_phase,
            result
                .terminated_by_iteration_budget
                .or(result.hit_max_iterations)
                .unwrap_or(false),
        );
        let instinct_count = task.instinct_ids.len() as f64;
        let ids: Vec<Value> = task
            .instinct_ids
            .iter()
            .map(|id| Value::from(id.as_str()))
            .collect();
        let written = self.storage.record_task_metric(&TaskMetric {
            id: metric_id.to_owned(),
            session_id: task.session_id,
            parent_task_id: task.parent_task_id,
            task_type: task.task_type,
            task_description: task.task_description,
            completion_status: status,
            paor_iterations: result.iterations,
            tool_call_count: result.tool_call_count,
            instinct_ids: Value::Array(ids),
            instinct_count,
            started_at: task.started_at,
            completed_at,
            duration_ms: completed_at - task.started_at,
        });
        if let Err(error) = written {
            warn_once(
                &self.task_write_failure_logged,
                "Task metrics write failed — task telemetry is NOT being recorded",
                &error,
            );
        }
    }

    /// Records one cross-session instinct retrieval; a failure is logged once per recorder.
    pub fn record_retrieval_metrics(&self, data: Retrieval) {
        let written = self.storage.record_retrieval_metric(&RetrievalMetric {
            id: format!("retrieval_{}", random_uuid()),
            retrieval_time_ms: data.retrieval_time_ms,
            candidates_loaded: data.candidates_loaded,
            instincts_scanned: data.instincts_scanned,
            scope_filtered: data.scope_filtered,
            insights_returned: data.insights_returned,
            recorded_at: date_now(),
        });
        if let Err(error) = written {
            warn_once(
                &self.retrieval_write_failure_logged,
                "Retrieval metrics write failed — retrieval telemetry is NOT being recorded",
                &error,
            );
        }
    }
}
