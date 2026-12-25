//! Folding raw rows older than the retention period into the all-time rollups.

use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};
use sb_sqlite::DbError;

use super::{DAY_MS, DEFAULT_METRICS_RETENTION_DAYS, MetricsStorage, Result, day_start};
use crate::host::date_now;
use crate::transaction::transaction;

const FOLD_TASKS: &str = r#"
        INSERT INTO task_metrics_rollup
          (day_start, session_id, task_type, completion_status, task_count,
           paor_iterations_sum, tool_call_sum, tasks_with_instincts, instinct_count_sum)
        SELECT (CAST(completed_at AS INTEGER) / 86400000) * 86400000, session_id, task_type, completion_status, COUNT(*),
          SUM(paor_iterations), SUM(tool_call_count),
          SUM(CASE WHEN instinct_count > 0 THEN 1 ELSE 0 END),
          SUM(CASE WHEN instinct_count > 0 THEN instinct_count ELSE 0 END)
        FROM task_metrics WHERE completed_at < ?
        GROUP BY 1, 2, 3, 4
        ON CONFLICT(day_start, session_id, task_type, completion_status) DO UPDATE SET
          task_count = task_count + excluded.task_count,
          paor_iterations_sum = paor_iterations_sum + excluded.paor_iterations_sum,
          tool_call_sum = tool_call_sum + excluded.tool_call_sum,
          tasks_with_instincts = tasks_with_instincts + excluded.tasks_with_instincts,
          instinct_count_sum = instinct_count_sum + excluded.instinct_count_sum
      "#;
const FOLD_INSTINCTS: &str = r#"
        INSERT INTO instinct_usage_rollup (instinct_id, usage_count, success_count)
        SELECT j.value, COUNT(*), SUM(CASE WHEN tm.completion_status = 'success' THEN 1 ELSE 0 END)
        FROM task_metrics tm, json_each(tm.instinct_ids) j WHERE tm.completed_at < ?
        GROUP BY j.value
        ON CONFLICT(instinct_id) DO UPDATE SET
          usage_count = usage_count + excluded.usage_count,
          success_count = success_count + excluded.success_count
      "#;
const DELETE_TASKS: &str = r#"DELETE FROM task_metrics WHERE completed_at < ?"#;
const FOLD_RETRIEVALS: &str = r#"
        INSERT INTO retrieval_metrics_rollup
          (day_start, retrievals, retrieval_time_sum, candidates_loaded_sum, instincts_scanned_sum, insights_returned_sum)
        SELECT (CAST(recorded_at AS INTEGER) / 86400000) * 86400000, COUNT(*), SUM(retrieval_time_ms),
          SUM(candidates_loaded), SUM(instincts_scanned), SUM(insights_returned)
        FROM retrieval_metrics WHERE recorded_at < ?
        GROUP BY 1
        ON CONFLICT(day_start) DO UPDATE SET
          retrievals = retrievals + excluded.retrievals,
          retrieval_time_sum = retrieval_time_sum + excluded.retrieval_time_sum,
          candidates_loaded_sum = candidates_loaded_sum + excluded.candidates_loaded_sum,
          instincts_scanned_sum = instincts_scanned_sum + excluded.instincts_scanned_sum,
          insights_returned_sum = insights_returned_sum + excluded.insights_returned_sum
      "#;
const DELETE_RETRIEVALS: &str = r#"DELETE FROM retrieval_metrics WHERE recorded_at < ?"#;

impl MetricsStorage {
    /// The cutoff is a UTC day boundary, so each rollup day is complete. Runs at
    /// `initialize` and then at most once a day from the record paths. `now: None` is now.
    pub fn apply_retention(&self, now: Option<f64>) -> Result<()> {
        self.ensure_connection()?;
        let now = now.unwrap_or_else(date_now);
        self.last_retention_at.set(now);
        let cutoff = day_start(now - DEFAULT_METRICS_RETENTION_DAYS * DAY_MS);
        self.on_database(move |c| {
            transaction::<_, DbError>(c, || {
                for sql in [
                    FOLD_TASKS,
                    FOLD_INSTINCTS,
                    DELETE_TASKS,
                    FOLD_RETRIEVALS,
                    DELETE_RETRIEVALS,
                ] {
                    sb_sqlite::run(c, sql, &[Value::Number(cutoff)])?;
                }
                Ok(())
            })
        })
    }

    /// The daily retention pass; a failure is logged, never lost with the metric.
    pub(super) fn maybe_apply_retention(&self) {
        if date_now() - self.last_retention_at.get() < DAY_MS {
            return;
        }
        if let Err(error) = self.apply_retention(None) {
            let mut meta = Meta::new();
            meta.insert("error", error.to_string());
            // A warning that cannot be written fails nothing here: its text is short.
            let _ = get_logger_safe().warn("Metrics retention pass failed", Some(meta));
        }
    }
}
