//! Memory, retrieval and re-retrieval.

use super::providers::EmbeddingProvider;

config_str_enum!(
    MemoryBackend {
        Agentdb = "agentdb",
        File = "file",
    }
);

#[derive(Clone, Debug, PartialEq)]
pub struct MemoryTierLimits {
    pub working: f64,
    pub ephemeral: f64,
    pub persistent: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnifiedMemoryConfig {
    pub dimensions: f64,
    pub auto_tiering: bool,
    pub auto_tiering_interval_ms: f64,
    pub promotion_threshold: f64,
    pub demotion_timeout_days: f64,
    pub tier_limits: MemoryTierLimits,
    pub ephemeral_ttl_hours: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecayLambdas {
    pub working: f64,
    pub ephemeral: f64,
    pub persistent: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MemoryDecayConfig {
    pub enabled: bool,
    pub lambdas: DecayLambdas,
    pub exempt_domains: Vec<String>,
    pub timeout_ms: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MemoryConsolidationConfig {
    pub enabled: bool,
    pub idle_minutes: f64,
    pub threshold: f64,
    pub batch_size: f64,
    pub min_cluster_size: f64,
    pub max_depth: f64,
    pub model_tier: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MemoryConfig {
    pub enabled: bool,
    pub db_path: String,
    pub backend: MemoryBackend,
    pub unified: UnifiedMemoryConfig,
    pub decay: MemoryDecayConfig,
    pub consolidation: MemoryConsolidationConfig,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RagConfig {
    pub enabled: bool,
    pub provider: EmbeddingProvider,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub dimensions: Option<f64>,
    pub context_max_tokens: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReRetrievalConfig {
    pub enabled: bool,
    pub interval: f64,
    pub topic_shift_enabled: bool,
    pub topic_shift_threshold: f64,
    pub max_re_retrievals: f64,
    pub timeout_ms: f64,
    pub memory_limit: f64,
    pub rag_top_k: f64,
}
