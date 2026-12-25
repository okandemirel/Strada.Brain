//! Memory, retrieval and re-retrieval.

use super::Fields;
use crate::config::config_types::types::memory::{
    DecayLambdas, MemoryBackend, MemoryConfig, MemoryConsolidationConfig, MemoryDecayConfig,
    MemoryTierLimits, RagConfig, ReRetrievalConfig, UnifiedMemoryConfig,
};
use crate::config::config_types::types::providers::EmbeddingProvider;

pub(super) fn memory(f: &Fields) -> MemoryConfig {
    MemoryConfig {
        enabled: f.flag("memoryEnabled"),
        db_path: f.str("memoryDbPath"),
        backend: f.pick(
            "memoryBackend",
            MemoryBackend::parse,
            MemoryBackend::Agentdb,
        ),
        unified: UnifiedMemoryConfig {
            dimensions: f.num("memoryDimensions"),
            auto_tiering: f.flag("memoryAutoTiering"),
            auto_tiering_interval_ms: f.num("memoryAutoTieringIntervalMs"),
            promotion_threshold: f.num("memoryPromotionThreshold"),
            demotion_timeout_days: f.num("memoryDemotionTimeoutDays"),
            tier_limits: MemoryTierLimits {
                working: f.num("memoryTierWorkingMax"),
                ephemeral: f.num("memoryTierEphemeralMax"),
                persistent: f.num("memoryTierPersistentMax"),
            },
            ephemeral_ttl_hours: f.num("memoryEphemeralTtlHours"),
        },
        decay: MemoryDecayConfig {
            enabled: f.flag("memoryDecayEnabled"),
            lambdas: DecayLambdas {
                working: f.num("memoryDecayLambdaWorking"),
                ephemeral: f.num("memoryDecayLambdaEphemeral"),
                persistent: f.num("memoryDecayLambdaPersistent"),
            },
            exempt_domains: f
                .str("memoryDecayExemptDomains")
                .split(',')
                .map(sb_js::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            timeout_ms: f.num("memoryDecayTimeoutMs"),
        },
        consolidation: MemoryConsolidationConfig {
            enabled: f.flag("memoryConsolidationEnabled"),
            idle_minutes: f.num("memoryConsolidationIdleMinutes"),
            threshold: f.num("memoryConsolidationThreshold"),
            batch_size: f.num("memoryConsolidationBatchSize"),
            min_cluster_size: f.num("memoryConsolidationMinClusterSize"),
            max_depth: f.num("memoryConsolidationMaxDepth"),
            model_tier: f.str("memoryConsolidationModelTier"),
        },
    }
}

pub(super) fn rag(f: &Fields) -> RagConfig {
    RagConfig {
        enabled: f.flag("ragEnabled"),
        provider: f.pick(
            "embeddingProvider",
            EmbeddingProvider::parse,
            EmbeddingProvider::Auto,
        ),
        model: f.opt("embeddingModel"),
        base_url: f.opt("embeddingBaseUrl"),
        dimensions: f.opt_num("embeddingDimensions"),
        context_max_tokens: f.num("ragContextMaxTokens"),
    }
}

pub(super) fn re_retrieval(f: &Fields) -> ReRetrievalConfig {
    ReRetrievalConfig {
        enabled: f.flag("stradaMemoryReRetrievalEnabled"),
        interval: f.num("stradaMemoryReRetrievalInterval"),
        topic_shift_enabled: f.flag("stradaMemoryTopicShiftEnabled"),
        topic_shift_threshold: f.num("stradaMemoryTopicShiftThreshold"),
        max_re_retrievals: f.num("stradaMemoryMaxReRetrievals"),
        timeout_ms: f.num("stradaMemoryReRetrievalTimeoutMs"),
        memory_limit: f.num("stradaMemoryReRetrievalMemoryLimit"),
        rag_top_k: f.num("stradaMemoryReRetrievalRagTopK"),
    }
}
