//! Totals over the raw rows and the rollups, and the instinct leaderboard.

use sb_js::json::{Object, Value};

use super::task_repo::number;
use super::{MetricsStorage, Result, day_start};
use crate::metrics::metrics_types::{InstinctLeaderboardEntry, MetricsAggregation, MetricsFilter};

/// The `WHERE` of the raw table, or (`time_column` `day_start`) of the daily rollup, where
/// `since` selects from the day that contains it.
pub(super) fn where_clause(
    filter: &MetricsFilter,
    time_column: &str,
    top_level_unless_typed: bool,
) -> (String, Vec<Value>) {
    let mut conditions: Vec<String> = Vec::new();
    let mut params: Vec<Value> = Vec::new();
    if top_level_unless_typed && filter.task_type.is_none() {
        conditions.push("task_type != 'subtask'".to_owned());
    }
    if let Some(session) = filter.session_id.as_deref().filter(|s| !s.is_empty()) {
        conditions.push("session_id = ?".to_owned());
        params.push(Value::from(session));
    }
    if let Some(kind) = filter.task_type {
        conditions.push("task_type = ?".to_owned());
        params.push(Value::from(kind.as_str()));
    }
    if let Some(status) = filter.completion_status {
        conditions.push("completion_status = ?".to_owned());
        params.push(Value::from(status.as_str()));
    }
    if let Some(since) = filter.since {
        conditions.push(format!("{time_column} >= ?"));
        params.push(Value::Number(if time_column == "day_start" {
            day_start(since)
        } else {
            since
        }));
    }
    if let Some(until) = filter.until {
        conditions.push(format!("{time_column} <= ?"));
        params.push(Value::Number(until));
    }
    let sql = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };
    (sql, params)
}

impl MetricsStorage {
    /// Aggregated metrics matching the filter: the retained raw rows plus the rollup of the
    /// pruned ones. With no task type the totals are top-level tasks.
    pub fn get_aggregation(&self, filter: &MetricsFilter) -> Result<MetricsAggregation> {
        self.ensure_connection()?;
        let (raw_where, raw_params) = where_clause(filter, "completed_at", true);
        let (rolled_where, rolled_params) = where_clause(filter, "day_start", true);

        let raw_query = format!(
            "SELECT
      COUNT(*) as total,
      SUM(CASE WHEN completion_status = 'success' THEN 1 ELSE 0 END) as success_count,
      SUM(CASE WHEN completion_status = 'failure' THEN 1 ELSE 0 END) as failure_count,
      SUM(CASE WHEN completion_status = 'partial' THEN 1 ELSE 0 END) as partial_count,
      SUM(paor_iterations) as iterations_sum,
      SUM(tool_call_count) as tool_calls_sum,
      SUM(CASE WHEN instinct_count > 0 THEN 1 ELSE 0 END) as tasks_with_instincts,
      SUM(CASE WHEN instinct_count > 0 THEN instinct_count ELSE 0 END) as instinct_count_sum
    FROM task_metrics {raw_where}"
        );
        let raw: Object = self
            .on_database(move |c| sb_sqlite::get(c, &raw_query, &raw_params))?
            .unwrap_or_default();

        let rolled_query = format!(
            "SELECT
      SUM(task_count) as total,
      SUM(CASE WHEN completion_status = 'success' THEN task_count ELSE 0 END) as success_count,
      SUM(CASE WHEN completion_status = 'failure' THEN task_count ELSE 0 END) as failure_count,
      SUM(CASE WHEN completion_status = 'partial' THEN task_count ELSE 0 END) as partial_count,
      SUM(paor_iterations_sum) as iterations_sum,
      SUM(tool_call_sum) as tool_calls_sum,
      SUM(tasks_with_instincts) as tasks_with_instincts,
      SUM(instinct_count_sum) as instinct_count_sum
    FROM task_metrics_rollup {rolled_where}"
        );
        let rolled: Object = self
            .on_database(move |c| sb_sqlite::get(c, &rolled_query, &rolled_params))?
            .unwrap_or_default();

        let add =
            |key: &str| number(&raw, key).unwrap_or(0.0) + number(&rolled, key).unwrap_or(0.0);
        let total = add("total");
        let success_count = add("success_count");
        let tasks_with_instincts = add("tasks_with_instincts");
        let per_task = |sum: f64| if total > 0.0 { sum / total } else { 0.0 };

        Ok(MetricsAggregation {
            total_tasks: total,
            success_count,
            failure_count: add("failure_count"),
            partial_count: add("partial_count"),
            completion_rate: per_task(success_count),
            avg_iterations: per_task(add("iterations_sum")),
            avg_tool_calls: per_task(add("tool_calls_sum")),
            tasks_with_instincts,
            instinct_reuse_pct: per_task(tasks_with_instincts) * 100.0,
            avg_instincts_per_informed_task: if tasks_with_instincts > 0.0 {
                add("instinct_count_sum") / tasks_with_instincts
            } else {
                0.0
            },
            lifecycle: None,
        })
    }

    /// Instinct ids ranked by usage count with success rates; 50 unless `limit` says
    /// otherwise.
    pub fn get_instinct_leaderboard(
        &self,
        limit: Option<f64>,
    ) -> Result<Vec<InstinctLeaderboardEntry>> {
        self.ensure_connection()?;
        let rows = self.leaderboard(vec![Value::Number(limit.unwrap_or(50.0))])?;
        Ok(rows
            .iter()
            .map(|row| InstinctLeaderboardEntry {
                instinct_id: row.get("instinct_id").cloned().unwrap_or_default(),
                usage_count: number(row, "usage_count").unwrap_or(0.0),
                task_success_rate: number(row, "task_success_rate").unwrap_or(0.0),
            })
            .collect())
    }
}
