//! Performance and extended statistics.

use super::{HnswStats, MemoryTier, QuantizationStats, TierStats};
use crate::memory::manager::MemoryStats;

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
