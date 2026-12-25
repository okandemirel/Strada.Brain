//! One consolidation cycle, and its dry run.

use std::rc::Rc;

use sb_contracts::memory::unified::unified_memory_interface::UnifiedMemoryEntry;
use sb_js::json::{Object, Value};
use sb_log::Level;
use sb_rt::{AbortSignal, start};

use super::{ConsolidationError, MemoryConsolidationEngine};
use crate::memory::unified::agentdb_sqlite::kept;
use crate::memory::unified::consolidation_types::{
    ConsolidationPreview, ConsolidationResult, CycleStatus,
};

fn payload<const N: usize>(members: [(&str, f64); N]) -> Object {
    let mut out = Object::new();
    for (name, value) in members {
        out.insert(name, Value::Number(value));
    }
    out
}

impl MemoryConsolidationEngine {
    /// Consolidates every tier; `signal` is looked at between clusters.
    pub async fn run_cycle(
        self: Rc<Self>,
        signal: AbortSignal,
    ) -> Result<ConsolidationResult, ConsolidationError> {
        self.emitter.emit(
            "consolidation:started",
            payload([("timestamp", sb_rt::date_now())]),
        );

        let clusters = start(self.clone().find_all_clusters()).await?;
        let found = clusters.len() as f64;

        if clusters.is_empty() {
            self.emitter.emit(
                "consolidation:completed",
                payload([("processed", 0.0), ("timestamp", sb_rt::date_now())]),
            );
            return Ok(ConsolidationResult {
                status: CycleStatus::Skipped,
                processed: 0.0,
                remaining: 0.0,
                clusters_found: 0.0,
                cost_usd: 0.0,
            });
        }

        let mut processed = 0.0;
        let mut total_cost = 0.0;

        for (i, cluster) in clusters.into_iter().enumerate() {
            if signal.aborted() {
                let remaining = found - i as f64;
                self.emitter.emit(
                    "consolidation:interrupted",
                    payload([
                        ("processed", processed),
                        ("remaining", remaining),
                        ("timestamp", sb_rt::date_now()),
                    ]),
                );
                return Ok(ConsolidationResult {
                    status: CycleStatus::Interrupted,
                    processed,
                    remaining,
                    clusters_found: found,
                    cost_usd: total_cost,
                });
            }

            let seed = cluster.seed_id.clone();
            match start(self.clone().process_cluster(cluster)).await {
                Ok(outcome) => {
                    total_cost += outcome.cost;
                    if !outcome.skipped {
                        processed += 1.0;
                    }
                }
                Err(error) => {
                    let mut meta = Object::new();
                    meta.insert("clusterId", Value::from(seed));
                    meta.insert("error", Value::from(error.thrown()));
                    self.logger.log(
                        Level::Warn,
                        "[Consolidation] Skipped cluster due to error",
                        meta,
                    );
                }
            }
        }

        self.emitter.emit(
            "consolidation:completed",
            payload([
                ("processed", processed),
                ("costUsd", total_cost),
                ("timestamp", sb_rt::date_now()),
            ]),
        );

        Ok(ConsolidationResult {
            status: CycleStatus::Completed,
            processed,
            remaining: 0.0,
            clusters_found: found,
            cost_usd: total_cost,
        })
    }

    /// The clusters and what summarizing them would cost; changes nothing.
    pub async fn preview(self: Rc<Self>) -> Result<ConsolidationPreview, ConsolidationError> {
        let clusters = start(self.clone().find_all_clusters()).await?;

        // About $0.001 per 1000 tokens of 4 characters.
        let per_cluster = if clusters.is_empty() {
            0.0
        } else {
            let entries = self.entries.borrow();
            let mut sum = 0.0;
            for cluster in &clusters {
                let mut chars = 0.0;
                for id in &cluster.member_ids {
                    chars += match entries.get(id) {
                        Some(entry) => content_length(&entry.borrow())?,
                        None => 0.0,
                    };
                }
                sum += (chars / 4000.0) * 0.001;
            }
            sum / clusters.len() as f64
        };

        let total = per_cluster * clusters.len() as f64;
        Ok(ConsolidationPreview {
            clusters,
            estimated_cost_per_cluster: per_cluster,
            total_estimated_cost: total,
        })
    }
}

/// `entry.content.length ?? 0`
fn content_length(entry: &UnifiedMemoryEntry) -> Result<f64, ConsolidationError> {
    Ok(match kept(entry, "content") {
        None => entry.base.content.units().len() as f64,
        Some(raw @ (Value::Undefined | Value::Null)) => {
            return Err(ConsolidationError::Type(format!(
                "Cannot read properties of {} (reading 'length')",
                if *raw == Value::Null {
                    "null"
                } else {
                    "undefined"
                }
            )));
        }
        Some(Value::Array(items)) => items.len() as f64,
        Some(_) => 0.0,
    })
}
