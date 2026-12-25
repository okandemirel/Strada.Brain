//! `getStats`.

use sb_contracts::AppError;
use sb_contracts::memory::memory_interface::MemoryStats;
use sb_contracts::memory::unified::unified_memory_interface::{
    CacheStats, HnswStats, MemoryTier, PerformanceMetrics, QuantizationStats, QuantizationType,
    TierStats, UnifiedMemoryStats,
};
use sb_js::json::{Object, Value};

use super::super::agentdb_sqlite::{has_tier, importance_score, kept, truthy};
use super::AgentDbMemory;

impl AgentDbMemory {
    pub fn get_stats(&self) -> Result<UnifiedMemoryStats, AppError> {
        let entries = self.0.sqlite.entries.borrow().values();
        let count =
            |test: &dyn Fn(&_) -> bool| entries.iter().filter(|e| test(&e.borrow())).count() as f64;
        let tiers = [
            MemoryTier::Working,
            MemoryTier::Ephemeral,
            MemoryTier::Persistent,
        ];
        let by_tier: Vec<(MemoryTier, f64)> = tiers
            .iter()
            .map(|tier| (tier.clone(), count(&|e| has_tier(e, tier))))
            .collect();

        let config = self.config();
        let stats = match self.store() {
            Some(store) => store.hnsw_stats()?,
            None => None,
        };
        let times = self.0.search_times.borrow();
        let average = if times.is_empty() {
            0.0
        } else {
            times.iter().fold(0.0, |a, b| a + b) / times.len() as f64
        };

        let limits = &config.max_entries_per_tier;
        let max_of = [limits.working, limits.ephemeral, limits.persistent];
        let tier_stats = tiers
            .iter()
            .zip(&by_tier)
            .zip(max_of)
            .map(|((tier, (_, entry_count)), max_entries)| {
                let scores: Vec<f64> = entries
                    .iter()
                    .filter(|e| has_tier(&e.borrow(), tier))
                    .map(|e| importance_score(&e.borrow()))
                    .collect();
                let average_importance = if scores.is_empty() {
                    0.5
                } else {
                    scores.iter().fold(0.0, |a, b| a + b) / scores.len() as f64
                };
                (
                    tier.clone(),
                    TierStats {
                        tier: tier.clone(),
                        entry_count: *entry_count,
                        max_entries,
                        oldest_entry_at: None,
                        newest_entry_at: None,
                        average_importance,
                    },
                )
            })
            .collect();

        let total = entries.len() as f64;
        let original_bytes = total * config.dimensions * 4.0;
        let compressed_bytes = stats
            .as_ref()
            .map_or(original_bytes, |s| s.memory_usage_bytes);
        let indexed = stats.as_ref().map_or(0.0, |s| s.element_count);
        let max_elements = max_of.iter().fold(0.0, |a, b| a + b);

        let of_type = |kind: &str| {
            count(&|e| {
                kept(e, "type").is_none() && e.body.entry_type().is_some_and(|t| t.as_str() == kind)
            })
        };
        let mut entries_by_type = Object::new();
        for kind in [
            "conversation",
            "analysis",
            "note",
            "insight",
            "error",
            "command",
            "task",
            "project",
        ] {
            entries_by_type.insert(kind, Value::Number(of_type(kind)));
        }
        let mut entries_by_importance = Object::new();
        for level in ["low", "medium", "high", "critical"] {
            let held =
                count(&|e| kept(e, "importance").is_none() && e.base.importance.as_str() == level);
            entries_by_importance.insert(level, Value::Number(held));
        }
        let archived = count(&|e| kept(e, "archived").map_or(e.base.archived, truthy));

        let (hits, misses) = (self.0.cache_hits.get(), self.0.cache_misses.get());
        let quantization = config.quantization_type;
        Ok(UnifiedMemoryStats {
            base: MemoryStats {
                total_entries: total,
                entries_by_type,
                entries_by_importance,
                conversation_count: of_type("conversation"),
                note_count: of_type("note"),
                error_count: of_type("error"),
                archived_count: archived,
                has_analysis_cache: self.0.cached_analysis.borrow().is_some(),
                storage_size_bytes: original_bytes,
                last_compacted_at: None,
                average_query_time_ms: average,
            },
            entries_by_tier: by_tier,
            hnsw_stats: HnswStats {
                indexed_vectors: indexed,
                dimensions: config.dimensions,
                ef_construction: config.hnsw_params.ef_construction,
                m: config.hnsw_params.m,
                ef_search: config.hnsw_params.ef_search,
                max_elements,
                current_count: indexed,
                memory_used_bytes: stats.as_ref().map_or(0.0, |s| s.memory_usage_bytes),
            },
            quantization_stats: QuantizationStats {
                r#type: quantization,
                original_size_bytes: original_bytes,
                compressed_size_bytes: compressed_bytes,
                compression_ratio: if compressed_bytes > 0.0 {
                    original_bytes / compressed_bytes
                } else {
                    1.0
                },
                bits_per_dimension: if quantization == QuantizationType::Scalar {
                    8.0
                } else {
                    32.0
                },
            },
            performance: PerformanceMetrics {
                avg_search_time_ms: average,
                last_search_time_ms: times.last().copied().unwrap_or(0.0),
                total_searches: times.len() as f64,
                cache_hit_rate: 0.0,
                index_build_time_ms: 0.0,
                memory_usage_bytes: original_bytes,
            },
            cache_stats: CacheStats {
                hits,
                misses,
                evictions: 0.0,
                current_size: total,
                max_size: max_elements,
                hit_rate: hits / f64::max(1.0, hits + misses),
            },
            tier_stats,
        })
    }
}
