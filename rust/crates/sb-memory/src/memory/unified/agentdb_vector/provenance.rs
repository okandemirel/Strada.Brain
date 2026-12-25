//! Which embedder made a vector, and what may enter the index.

use sb_contracts::memory::unified::unified_memory_interface::{
    DEFAULT_PROVIDER_PROVENANCE, HISTOGRAM_PROVENANCE, UNKNOWN_PROVENANCE, UnifiedMemoryConfig,
};

use super::is_hash_based_embedding;

/// Provenance the configured provider stamps on its vectors.
pub fn provider_provenance(config: &UnifiedMemoryConfig) -> String {
    config
        .embedding_provider_id
        .clone()
        .unwrap_or_else(|| DEFAULT_PROVIDER_PROVENANCE.to_owned())
}

/// Provenance the HNSW index holds: the provider's, or the histogram's when there is none.
pub fn index_provenance(config: &UnifiedMemoryConfig) -> String {
    if config.embedding_provider.is_some() {
        provider_provenance(config)
    } else {
        HISTOGRAM_PROVENANCE.to_owned()
    }
}

/// True when the vector may enter, and be compared in, the HNSW index.
pub fn can_enter_index(
    config: &UnifiedMemoryConfig,
    embedding: Option<&[f64]>,
    provenance: Option<&str>,
) -> bool {
    match embedding {
        Some(vector) if vector.len() as f64 == config.dimensions => {
            provenance == Some(index_provenance(config).as_str())
        }
        _ => false,
    }
}

/// Provenance of a stored vector that carries none: hash-shaped is a histogram, else unknown.
pub fn infer_provenance(embedding: Option<&[f64]>) -> Option<String> {
    let embedding = embedding.filter(|e| !e.is_empty())?;
    let provenance = if is_hash_based_embedding(embedding) {
        HISTOGRAM_PROVENANCE
    } else {
        UNKNOWN_PROVENANCE
    };
    Some(provenance.to_owned())
}

/// Why a stored vector must be embedded again before it can serve the provider index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReEmbedReason {
    Histogram,
    Unknown,
    Foreign,
}

pub fn needs_re_embedding(
    config: &UnifiedMemoryConfig,
    embedding: Option<&[f64]>,
    provenance: Option<&str>,
) -> Option<ReEmbedReason> {
    let embedding = embedding.filter(|e| !e.is_empty())?;
    let provenance = match provenance {
        Some(p) => p.to_owned(),
        None => infer_provenance(Some(embedding))?,
    };
    if provenance == HISTOGRAM_PROVENANCE {
        Some(ReEmbedReason::Histogram)
    } else if provenance == UNKNOWN_PROVENANCE {
        Some(ReEmbedReason::Unknown)
    } else if provenance != provider_provenance(config) {
        Some(ReEmbedReason::Foreign)
    } else {
        None
    }
}
