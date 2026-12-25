//! `getHealth`.

use sb_contracts::AppError;
use sb_contracts::memory::memory_interface::{IndexHealth, MemoryHealth};

use super::AdaptedMemory;

pub(super) fn health<M: AdaptedMemory>(agentdb: &M) -> Result<MemoryHealth, AppError> {
    let stats = agentdb.get_stats()?;
    let index_health = agentdb.get_index_health()?;

    let mut issues = index_health.issues.clone();
    let effective_max = stats.hnsw_stats.max_elements;

    if stats.base.total_entries > effective_max * 0.9 {
        issues.push("Memory near capacity".into());
    }

    let index_status = if index_health.is_healthy {
        IndexHealth::Healthy
    } else if issues.len() > 2 {
        IndexHealth::Critical
    } else {
        IndexHealth::Degraded
    };

    Ok(MemoryHealth {
        healthy: issues.is_empty(),
        issues,
        storage_usage_percent: if effective_max > 0.0 {
            (stats.base.total_entries / effective_max) * 100.0
        } else {
            0.0
        },
        index_health: index_status,
    })
}
