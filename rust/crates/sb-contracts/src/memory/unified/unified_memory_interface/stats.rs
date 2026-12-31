//! Performance and extended statistics.

use super::{HnswStats, MemoryTier, QuantizationStats, TierStats};
use crate::memory::manager::MemoryStats;
use sb_js::json::{Object, Value};

#[derive(Clone, Debug, PartialEq)]
pub struct PerformanceMetrics {
    pub avg_search_time_ms: f64,
    pub last_search_time_ms: f64,
    pub total_searches: f64,
    pub cache_hit_rate: f64,
    pub index_build_time_ms: f64,
    pub memory_usage_bytes: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CacheStats {
    pub hits: f64,
    pub misses: f64,
    pub evictions: f64,
    pub current_size: f64,
    pub max_size: f64,
    pub hit_rate: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnifiedMemoryStats {
    pub base: MemoryStats,
    /// In the order the store sets them.
    pub entries_by_tier: Vec<(MemoryTier, f64)>,
    pub hnsw_stats: HnswStats,
    pub quantization_stats: QuantizationStats,
    pub performance: PerformanceMetrics,
    pub cache_stats: CacheStats,
    pub tier_stats: Vec<(MemoryTier, TierStats)>,
}

fn record<const N: usize>(members: [(&str, Value); N]) -> Value {
    Value::Object(members.into_iter().collect())
}

impl UnifiedMemoryStats {
    /// The object as JSON shows it, members in the order the store sets them.
    pub fn to_object(&self) -> Object {
        let mut out = self.base.to_object();
        let by_tier: Object = self
            .entries_by_tier
            .iter()
            .map(|(tier, count)| (tier.as_str(), Value::Number(*count)))
            .collect();
        out.insert("entriesByTier", Value::Object(by_tier));
        let index = &self.hnsw_stats;
        out.insert(
            "hnswStats",
            record([
                ("indexedVectors", index.indexed_vectors.into()),
                ("dimensions", index.dimensions.into()),
                ("efConstruction", index.ef_construction.into()),
                ("M", index.m.into()),
                ("efSearch", index.ef_search.into()),
                ("maxElements", index.max_elements.into()),
                ("currentCount", index.current_count.into()),
                ("memoryUsedBytes", index.memory_used_bytes.into()),
            ]),
        );
        let quantized = &self.quantization_stats;
        out.insert(
            "quantizationStats",
            record([
                ("type", quantized.r#type.as_str().into()),
                ("originalSizeBytes", quantized.original_size_bytes.into()),
                (
                    "compressedSizeBytes",
                    quantized.compressed_size_bytes.into(),
                ),
                ("compressionRatio", quantized.compression_ratio.into()),
                ("bitsPerDimension", quantized.bits_per_dimension.into()),
            ]),
        );
        let speed = &self.performance;
        out.insert(
            "performance",
            record([
                ("avgSearchTimeMs", speed.avg_search_time_ms.into()),
                ("lastSearchTimeMs", speed.last_search_time_ms.into()),
                ("totalSearches", speed.total_searches.into()),
                ("cacheHitRate", speed.cache_hit_rate.into()),
                ("indexBuildTimeMs", speed.index_build_time_ms.into()),
                ("memoryUsageBytes", speed.memory_usage_bytes.into()),
            ]),
        );
        let cache = &self.cache_stats;
        out.insert(
            "cacheStats",
            record([
                ("hits", cache.hits.into()),
                ("misses", cache.misses.into()),
                ("evictions", cache.evictions.into()),
                ("currentSize", cache.current_size.into()),
                ("maxSize", cache.max_size.into()),
                ("hitRate", cache.hit_rate.into()),
            ]),
        );
        let tiers: Object = self
            .tier_stats
            .iter()
            .map(|(name, held)| {
                let mut tier = Object::new();
                tier.insert("tier", held.tier.as_str());
                tier.insert("entryCount", held.entry_count);
                tier.insert("maxEntries", held.max_entries);
                if let Some(at) = held.oldest_entry_at {
                    tier.insert("oldestEntryAt", at);
                }
                if let Some(at) = held.newest_entry_at {
                    tier.insert("newestEntryAt", at);
                }
                tier.insert("averageImportance", held.average_importance);
                (name.as_str(), Value::Object(tier))
            })
            .collect();
        out.insert("tierStats", Value::Object(tiers));
        out
    }
}
