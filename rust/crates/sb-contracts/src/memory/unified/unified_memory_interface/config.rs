//! Configuration.

use std::rc::Rc;

use sb_js::JsString;

use super::{MemoryTier, PartialTierConfig, QuantizationType};
use crate::{AppError, LocalFuture};

/// Text to its vector.
pub type EmbeddingFn = Rc<dyn Fn(JsString) -> LocalFuture<'static, Result<Vec<f64>, AppError>>>;
/// One vector for each text, in order.
pub type EmbeddingBatchFn =
    Rc<dyn Fn(Vec<JsString>) -> LocalFuture<'static, Result<Vec<Vec<f64>>, AppError>>>;

#[derive(Clone, Debug, PartialEq)]
pub struct MaxEntriesPerTier {
    pub working: f64,
    pub ephemeral: f64,
    pub persistent: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HnswParams {
    pub ef_construction: f64,
    /// `M`.
    pub m: f64,
    pub ef_search: f64,
}

#[derive(Clone)]
pub struct UnifiedMemoryConfig {
    pub db_path: String,
    pub dimensions: f64,
    pub max_entries_per_tier: MaxEntriesPerTier,
    /// In the order given.
    pub tier_configs: Option<Vec<(MemoryTier, PartialTierConfig)>>,
    pub hnsw_params: HnswParams,
    pub quantization_type: QuantizationType,
    pub cache_size: f64,
    pub enable_auto_tiering: bool,
    pub ephemeral_ttl_ms: f64,
    pub auto_compact_threshold: Option<f64>,
    /// Without one a hash-based fallback is used.
    pub embedding_provider: Option<EmbeddingFn>,
    pub embedding_provider_batch: Option<EmbeddingBatchFn>,
    /// "provider" when unset.
    pub embedding_provider_id: Option<String>,
}

/// The embedder part of a memory config.
#[derive(Clone)]
pub struct MemoryEmbeddingConfig {
    pub dimensions: f64,
    pub embedding_provider: Option<EmbeddingFn>,
    pub embedding_provider_batch: Option<EmbeddingBatchFn>,
    pub embedding_provider_id: Option<String>,
}

/// `DEFAULT_MEMORY_CONFIG`. A function, since the config type holds functions of one thread.
pub fn default_memory_config() -> UnifiedMemoryConfig {
    UnifiedMemoryConfig {
        db_path: ".memory/agentdb".to_owned(),
        dimensions: 1536.0,
        max_entries_per_tier: MaxEntriesPerTier {
            working: 100.0,
            ephemeral: 1000.0,
            persistent: 10000.0,
        },
        tier_configs: None,
        hnsw_params: HnswParams {
            ef_construction: 200.0,
            m: 16.0,
            ef_search: 128.0,
        },
        quantization_type: QuantizationType::Scalar,
        cache_size: 1000.0,
        enable_auto_tiering: true,
        ephemeral_ttl_ms: 86_400_000.0,
        auto_compact_threshold: Some(0.9),
        embedding_provider: None,
        embedding_provider_batch: None,
        embedding_provider_id: None,
    }
}
