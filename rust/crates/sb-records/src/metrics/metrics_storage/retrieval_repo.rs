//! The `retrieval_metrics` rows and what is averaged over them.

use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::task_repo::number;
use super::{MetricsStorage, Result, day_start};
use crate::metrics::metrics_types::{RetrievalAggregation, RetrievalMetric};

fn row_to_retrieval(row: &Object) -> RetrievalMetric {
    let count = |key: &str| number(row, key).unwrap_or(0.0);
    RetrievalMetric {
        id: row
            .get("id")
            .and_then(Value::as_str)
            .map(JsString::to_string_lossy)
            .unwrap_or_default(),
        retrieval_time_ms: count("retrieval_time_ms"),
        candidates_loaded: count("candidates_loaded"),
        instincts_scanned: count("instincts_scanned"),
        scope_filtered: count("scope_filtered"),
        insights_returned: count("insights_returned"),
        recorded_at: count("recorded_at"),
    }
}

impl MetricsStorage {
    /// Records one instinct retrieval.
    pub fn record_retrieval_metric(&self, metric: &RetrievalMetric) -> Result<()> {
        self.ensure_connection()?;
        self.maybe_apply_retention();
        let params = vec![
            Value::from(metric.id.as_str()),
            Value::Number(metric.retrieval_time_ms),
            Value::Number(metric.candidates_loaded),
            Value::Number(metric.instincts_scanned),
            Value::Number(metric.scope_filtered),
            Value::Number(metric.insights_returned),
            Value::Number(metric.recorded_at),
        ];
        self.insert_retrieval(params)
    }

    /// Most recent retrieval rows, newest first; 100 unless `limit` says otherwise.
    pub fn get_retrieval_metrics(&self, limit: Option<f64>) -> Result<Vec<RetrievalMetric>> {
        self.ensure_connection()?;
        let params = [Value::Number(limit.unwrap_or(100.0))];
        let rows = self.on_database(move |c| {
            sb_sqlite::all(
                c,
                "SELECT * FROM retrieval_metrics ORDER BY recorded_at DESC LIMIT ?",
                &params,
            )
        })?;
        Ok(rows.iter().map(row_to_retrieval).collect())
    }

    /// Aggregate over retrievals recorded at or after `since`, all time when omitted.
    /// Rolled-up days count whole.
    pub fn get_retrieval_aggregation(&self, since: Option<f64>) -> Result<RetrievalAggregation> {
        self.ensure_connection()?;
        let raw = if since.is_some() {
            "WHERE recorded_at >= ?"
        } else {
            ""
        };
        let roll = if since.is_some() {
            "WHERE day_start >= ?"
        } else {
            ""
        };
        let params: Vec<Value> = since
            .map(|since| vec![Value::Number(since), Value::Number(day_start(since))])
            .unwrap_or_default();
        let query = format!(
            "SELECT SUM(n) as total, SUM(time_sum) as time_sum, SUM(loaded_sum) as loaded_sum,
        SUM(scanned_sum) as scanned_sum, SUM(returned_sum) as returned_sum FROM (
          SELECT COUNT(*) as n, SUM(retrieval_time_ms) as time_sum, SUM(candidates_loaded) as loaded_sum,
            SUM(instincts_scanned) as scanned_sum, SUM(insights_returned) as returned_sum
            FROM retrieval_metrics {raw}
          UNION ALL
          SELECT SUM(retrievals), SUM(retrieval_time_sum), SUM(candidates_loaded_sum),
            SUM(instincts_scanned_sum), SUM(insights_returned_sum)
            FROM retrieval_metrics_rollup {roll}
        )"
        );
        let row = self
            .on_database(move |c| sb_sqlite::get(c, &query, &params))?
            .unwrap_or_default();
        let total = number(&row, "total").unwrap_or(0.0);
        let avg = |key: &str| {
            if total > 0.0 {
                number(&row, key).unwrap_or(0.0) / total
            } else {
                0.0
            }
        };
        Ok(RetrievalAggregation {
            retrievals: total,
            avg_retrieval_time_ms: avg("time_sum"),
            avg_candidates_loaded: avg("loaded_sum"),
            avg_instincts_scanned: avg("scanned_sum"),
            avg_insights_returned: avg("returned_sum"),
        })
    }
}
