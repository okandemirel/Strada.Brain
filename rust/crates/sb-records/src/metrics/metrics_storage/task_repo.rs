//! The `task_metrics` rows.

use sb_js::JsString;
use sb_js::json::{self, Object, Value};

use super::aggregation::where_clause;
use super::{MetricsStorage, Result};
use crate::metrics::metrics_types::{CompletionStatus, MetricsFilter, TaskMetric, TaskType};
use crate::stored::json_source;

fn string(row: &Object, key: &str) -> Option<String> {
    row.get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

pub(super) fn number(row: &Object, key: &str) -> Option<f64> {
    row.get(key).and_then(Value::as_number)
}

fn row_to_metric(row: &Object) -> Result<TaskMetric> {
    let text = |key: &str| string(row, key).unwrap_or_default();
    let count = |key: &str| number(row, key).unwrap_or(0.0);
    Ok(TaskMetric {
        id: text("id"),
        session_id: text("session_id"),
        parent_task_id: string(row, "parent_task_id"),
        // The table's checks allow no other words.
        task_type: TaskType::parse(&text("task_type")).unwrap_or(TaskType::Interactive),
        task_description: row
            .get("task_description")
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_default(),
        completion_status: CompletionStatus::parse(&text("completion_status"))
            .unwrap_or(CompletionStatus::Partial),
        paor_iterations: count("paor_iterations"),
        tool_call_count: count("tool_call_count"),
        instinct_ids: json::parse(&json_source(row.get("instinct_ids")))?,
        instinct_count: count("instinct_count"),
        started_at: count("started_at"),
        completed_at: count("completed_at"),
        duration_ms: count("duration_ms"),
    })
}

impl MetricsStorage {
    /// Records a task metric row.
    pub fn record_task_metric(&self, metric: &TaskMetric) -> Result<()> {
        self.ensure_connection()?;
        self.maybe_apply_retention();
        let text = |value: &str| Value::from(value);
        let ids = match &metric.instinct_ids {
            // `JSON.stringify(undefined)` is `undefined`, which binds as NULL.
            Value::Undefined => Value::Null,
            ids => Value::from(json::stringify(ids)?),
        };
        let params = vec![
            text(&metric.id),
            text(&metric.session_id),
            metric
                .parent_task_id
                .as_deref()
                .map_or(Value::Null, Value::from),
            text(metric.task_type.as_str()),
            Value::String(metric.task_description.clone()),
            text(metric.completion_status.as_str()),
            Value::Number(metric.paor_iterations),
            Value::Number(metric.tool_call_count),
            ids,
            Value::Number(metric.instinct_count),
            Value::Number(metric.started_at),
            Value::Number(metric.completed_at),
            Value::Number(metric.duration_ms),
        ];
        self.insert_task(params)
    }

    /// Task metrics matching the filter, newest first.
    pub fn get_task_metrics(&self, filter: &MetricsFilter) -> Result<Vec<TaskMetric>> {
        self.ensure_connection()?;
        let (sql, mut params) = where_clause(filter, "completed_at", false);
        params.push(Value::Number(filter.limit.unwrap_or(100.0)));
        let query = format!("SELECT * FROM task_metrics {sql} ORDER BY completed_at DESC LIMIT ?");
        let rows = self.on_database(move |c| sb_sqlite::all(c, &query, &params))?;
        rows.iter().map(row_to_metric).collect()
    }
}
