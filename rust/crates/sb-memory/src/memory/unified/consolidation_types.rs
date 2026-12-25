//! `memory/unified/consolidation-types.ts`.

use sb_contracts::memory::unified::unified_memory_interface::MemoryTier;

/// Configuration of the consolidation engine.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsolidationConfig {
    pub enabled: bool,
    /// Minutes of idle time before consolidation triggers.
    pub idle_minutes: f64,
    /// Cosine similarity threshold for clustering.
    pub threshold: f64,
    /// Most entries to consider per cycle.
    pub batch_size: f64,
    pub min_cluster_size: f64,
    pub max_depth: f64,
    pub model_tier: String,
    pub min_age_ms: f64,
}

/// Similar entries of one tier.
#[derive(Clone, Debug, PartialEq)]
pub struct MemoryCluster {
    pub seed_id: String,
    /// The seed first.
    pub member_ids: Vec<String>,
    pub avg_similarity: f64,
    pub tier: MemoryTier,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CycleStatus {
    Completed,
    Interrupted,
    Skipped,
}

impl CycleStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            CycleStatus::Completed => "completed",
            CycleStatus::Interrupted => "interrupted",
            CycleStatus::Skipped => "skipped",
        }
    }
}

/// Result of a consolidation cycle.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsolidationResult {
    pub status: CycleStatus,
    pub processed: f64,
    pub remaining: f64,
    pub clusters_found: f64,
    pub cost_usd: f64,
}

/// A dry run.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsolidationPreview {
    pub clusters: Vec<MemoryCluster>,
    pub estimated_cost_per_cluster: f64,
    pub total_estimated_cost: f64,
}

/// A record of one consolidation.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsolidationLogEntry {
    pub id: String,
    pub summary_entry_id: String,
    pub source_entry_ids: Vec<String>,
    pub similarity_score: f64,
    pub model_used: String,
    pub cost: f64,
    pub timestamp: f64,
    pub depth: f64,
    /// "completed" or "undone".
    pub status: String,
    pub agent_id: Option<String>,
}

/// A completed merge that was decided on character-histogram similarity.
#[derive(Clone, Debug, PartialEq)]
pub struct HistogramMerge {
    /// What `undo` takes.
    pub log_id: String,
    pub summary_entry_id: String,
    pub source_entry_ids: Vec<String>,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConsolidationTierStats {
    /// Soft-deleted by consolidation.
    pub clustered: f64,
    pub pending: f64,
    pub total: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConsolidationStats {
    /// Working, ephemeral, persistent.
    pub per_tier: Vec<(MemoryTier, ConsolidationTierStats)>,
    pub lifetime_savings: f64,
    pub total_runs: f64,
    pub total_cost_usd: f64,
}
