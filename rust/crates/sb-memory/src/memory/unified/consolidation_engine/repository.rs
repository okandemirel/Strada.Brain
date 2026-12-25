//! The consolidation log and columns: schema, the startup sweep, statistics.

use sb_contracts::memory::unified::unified_memory_interface::MemoryTier;
use sb_js::json::{Object, Value};
use sb_log::Level;

use super::cluster_planner::ALL_TIERS;
use super::merge_executor::{
    DELETE_SUMMARY, INSERT_MEMORY, INSERT_PENDING_LOG, MARK_LOG_COMPLETED, MARK_LOG_FAILED,
    SOFT_DELETE, UNFLAG,
};
use super::{ConsolidationError, MemoryConsolidationEngine};
use crate::memory::unified::agentdb_sqlite::{ensure_consolidation_columns, has_tier};
use crate::memory::unified::consolidation_types::{ConsolidationStats, ConsolidationTierStats};

const LOG_SCHEMA: &str = "
      CREATE TABLE IF NOT EXISTS consolidation_log (
        id TEXT PRIMARY KEY,
        summary_entry_id TEXT NOT NULL,
        source_entry_ids TEXT NOT NULL,
        similarity_score REAL NOT NULL,
        model_used TEXT NOT NULL,
        cost REAL NOT NULL DEFAULT 0.0,
        timestamp INTEGER NOT NULL,
        depth INTEGER NOT NULL DEFAULT 1,
        status TEXT NOT NULL DEFAULT 'completed',
        agent_id TEXT
      );
      CREATE INDEX IF NOT EXISTS idx_consolidation_log_timestamp ON consolidation_log(timestamp DESC);
      CREATE INDEX IF NOT EXISTS idx_consolidation_log_status ON consolidation_log(status);
    ";

/// How old a 'pending' row must be to count as left by a crash.
const STALE_WINDOW_MS: f64 = 60.0 * 60.0 * 1000.0;

impl MemoryConsolidationEngine {
    pub(super) fn ensure_schema(&self) -> Result<(), ConsolidationError> {
        self.db.with(&self.handle, |c| {
            ensure_consolidation_columns(c)?;
            sb_sqlite::exec(c, LOG_SCHEMA)?;
            sb_sqlite::exec(
                c,
                "CREATE INDEX IF NOT EXISTS idx_consolidated_into ON memories(consolidated_into);",
            )?;
            for sql in [
                SOFT_DELETE,
                INSERT_MEMORY,
                INSERT_PENDING_LOG,
                MARK_LOG_COMPLETED,
                MARK_LOG_FAILED,
                UNFLAG,
                DELETE_SUMMARY,
            ] {
                sb_sqlite::check(c, sql)?;
            }
            Ok(())
        })?;
        Ok(())
    }

    /// Fails the 'pending' rows a crash left behind; the count of rows changed.
    pub fn mark_stale_pending_failed(&self, stale_window_ms: Option<f64>) -> f64 {
        let cutoff = sb_rt::date_now() - stale_window_ms.unwrap_or(STALE_WINDOW_MS);
        let swept = self.db.with(&self.handle, move |c| {
            let rows = sb_sqlite::all(
                c,
                "SELECT id FROM consolidation_log WHERE status = 'pending' AND timestamp < ?",
                &[Value::Number(cutoff)],
            )?;
            if rows.is_empty() {
                return Ok(0);
            }
            let update =
                "UPDATE consolidation_log SET status = 'failed' WHERE id = ? AND status = 'pending'";
            sb_sqlite::check(c, update)?;
            for row in &rows {
                let id = row.get("id").cloned().unwrap_or_default();
                sb_sqlite::run(c, update, &[id])?;
            }
            Ok(rows.len())
        });
        let mut meta = Object::new();
        match swept {
            Ok(0) => 0.0,
            Ok(count) => {
                meta.insert("count", Value::Number(count as f64));
                meta.insert("cutoff", Value::Number(cutoff));
                self.logger.log(
                    Level::Warn,
                    "[Consolidation] Marked stale pending log rows as failed",
                    meta,
                );
                count as f64
            }
            Err(error) => {
                meta.insert(
                    "error",
                    Value::from(ConsolidationError::from(error).thrown()),
                );
                self.logger
                    .log(Level::Error, "[Consolidation] Startup janitor failed", meta);
                0.0
            }
        }
    }

    fn count(
        &self,
        sql: &'static str,
        params: Vec<Value>,
        column: &'static str,
    ) -> Result<f64, ConsolidationError> {
        let row = self
            .db
            .with(&self.handle, move |c| sb_sqlite::get(c, sql, &params))?;
        Ok(row
            .and_then(|r| r.get(column).and_then(Value::as_number))
            .unwrap_or(0.0))
    }

    /// Per tier counts and lifetime totals.
    pub fn get_stats(&self) -> Result<ConsolidationStats, ConsolidationError> {
        let mut per_tier: Vec<(MemoryTier, ConsolidationTierStats)> = Vec::new();
        for tier in ALL_TIERS {
            let total = self
                .entries
                .borrow()
                .values()
                .iter()
                .filter(|e| has_tier(&e.borrow(), &tier))
                .count() as f64;
            let clustered = self.count(
                "SELECT COUNT(*) as cnt FROM memories WHERE consolidated_into IS NOT NULL AND json_extract(value, '$.tier') = ?",
                vec![Value::from(tier.as_str())],
                "cnt",
            )?;
            per_tier.push((
                tier,
                ConsolidationTierStats {
                    clustered,
                    pending: total,
                    total: total + clustered,
                },
            ));
        }

        let row = self.db.with(&self.handle, |c| {
            sb_sqlite::get(
                c,
                "SELECT COUNT(*) as totalRuns, COALESCE(SUM(cost), 0) as totalCost FROM consolidation_log WHERE status = 'completed'",
                &[],
            )
        })?;
        let number = |name: &str| {
            row.as_ref()
                .and_then(|r| r.get(name).and_then(Value::as_number))
                .unwrap_or(0.0)
        };
        let lifetime_savings = self.count(
            "SELECT COALESCE(SUM(json_array_length(source_entry_ids) - 1), 0) as savings FROM consolidation_log WHERE status = 'completed'",
            Vec::new(),
            "savings",
        )?;

        Ok(ConsolidationStats {
            per_tier,
            lifetime_savings,
            total_runs: number("totalRuns"),
            total_cost_usd: number("totalCost"),
        })
    }
}
