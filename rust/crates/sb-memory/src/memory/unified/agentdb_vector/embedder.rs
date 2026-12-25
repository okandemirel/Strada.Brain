//! Making a vector, by the provider or from the characters.

use sb_contracts::AppError;
use sb_contracts::memory::unified::unified_memory_interface::{
    HISTOGRAM_PROVENANCE, UnifiedMemoryConfig,
};
use sb_js::JsString;
use sb_log::log;
use sb_rt::start;

use super::provider_provenance;
use crate::memory::unified::agentdb_sqlite::thrown;

/// A vector and which embedder made it.
#[derive(Clone, Debug, PartialEq)]
pub struct ProvenancedEmbedding {
    pub embedding: Vec<f64>,
    pub provenance: String,
}

/// The character-histogram fallback; not semantic.
pub fn histogram_embedding(
    config: &UnifiedMemoryConfig,
    text: &JsString,
) -> Result<Vec<f64>, AppError> {
    let dimensions = config.dimensions;
    if dimensions < 0.0 || dimensions.fract() != 0.0 || dimensions >= 4_294_967_296.0 {
        return Err(AppError {
            name: "RangeError".to_owned(),
            ..AppError::new("Invalid array length")
        });
    }
    let size = dimensions as usize;
    let mut embedding = vec![0.0_f64; size];
    if size > 0 {
        for (i, unit) in text.units().iter().enumerate() {
            if let Some(slot) = embedding.get_mut(i % size) {
                *slot += f64::from(*unit) / 255.0;
            }
        }
    }
    let magnitude = f64::sqrt(embedding.iter().fold(0.0, |a, b| a + b * b));
    if magnitude > 0.0 {
        for value in &mut embedding {
            *value /= magnitude;
        }
    }
    Ok(embedding)
}

/// Embeds `text` and says which embedder did it. A failing provider gives a histogram vector.
pub async fn embed_with_provenance(
    config: UnifiedMemoryConfig,
    text: JsString,
) -> Result<ProvenancedEmbedding, AppError> {
    if let Some(provider) = &config.embedding_provider {
        match start(provider(text.clone())).await {
            Ok(embedding) => {
                return Ok(ProvenancedEmbedding {
                    embedding,
                    provenance: provider_provenance(&config),
                });
            }
            Err(error) => log!(
                Warn,
                "[AgentDBMemory] Embedding provider failed — histogram vector stamped 'histogram', kept out of the provider index",
                "error" => thrown(&error.name, &error.message)
            ),
        }
    }
    Ok(ProvenancedEmbedding {
        embedding: histogram_embedding(&config, &text)?,
        provenance: HISTOGRAM_PROVENANCE.to_owned(),
    })
}

/// True for a vector shaped like the histogram's: nothing negative and little spread.
pub fn is_hash_based_embedding(embedding: &[f64]) -> bool {
    if embedding.is_empty() || !embedding.iter().all(|v| *v >= 0.0) {
        return false;
    }
    let length = embedding.len() as f64;
    let mean = embedding.iter().fold(0.0, |a, b| a + b) / length;
    let variance = embedding
        .iter()
        .fold(0.0, |a, b| a + (b - mean) * (b - mean))
        / length;
    variance < 0.01
}
