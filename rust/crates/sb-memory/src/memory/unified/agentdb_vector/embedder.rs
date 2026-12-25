//! Making a vector, by the provider or from the characters.

use sb_contracts::AppError;
use sb_contracts::memory::unified::unified_memory_interface::{
    HISTOGRAM_PROVENANCE, UnifiedMemoryConfig,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::number::number_to_string;
use sb_log::log;
use sb_rt::{start, yield_now};

use super::provider_provenance;
use crate::memory::unified::agentdb_sqlite::{EntryRef, kept, numeric, thrown};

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
            Err(error) => provider_failed(&error),
        }
    }
    Ok(ProvenancedEmbedding {
        embedding: histogram_embedding(&config, &text)?,
        provenance: HISTOGRAM_PROVENANCE.to_owned(),
    })
}

fn provider_failed(error: &AppError) {
    log!(
        Warn,
        "[AgentDBMemory] Embedding provider failed — histogram vector stamped 'histogram', kept out of the provider index",
        "error" => thrown(&error.name, &error.message)
    );
}

fn type_error(message: impl Into<String>) -> AppError {
    AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(message)
    }
}

/// What the provider throws for a stored content that is no text: it hashes a text for its
/// cache first, and the hash takes nothing else.
pub(super) fn refused_content(content: &Value) -> AppError {
    let received = match content {
        Value::Undefined => "undefined".to_owned(),
        Value::Null => "null".to_owned(),
        Value::Bool(b) => format!("type boolean ({b})"),
        Value::Number(n) if *n == 0.0 && n.is_sign_negative() => "type number (-0)".to_owned(),
        Value::Number(n) => format!("type number ({})", number_to_string(*n)),
        Value::Array(_) => "an instance of Array".to_owned(),
        _ => "an instance of Object".to_owned(),
    };
    AppError {
        name: "TypeError [ERR_INVALID_ARG_TYPE]".to_owned(),
        ..AppError::new(format!(
            "The \"data\" argument must be of type string or an instance of Buffer, TypedArray, or DataView. Received {received}"
        ))
    }
}

/// The two ticks the provider's refusal takes: it awaits its cache, and its caller awaits it.
pub(super) async fn refusal_passes() {
    yield_now().await;
    yield_now().await;
}

/// `histogramEmbedding(config, content)` of a content that is no text: only its `length` is
/// read, and a character of it when there is one.
fn histogram_of_other(config: &UnifiedMemoryConfig, content: &Value) -> Result<Vec<f64>, AppError> {
    let empty = histogram_embedding(config, &JsString::from(""))?;
    let length = match content {
        Value::Undefined | Value::Null => {
            let name = if *content == Value::Null {
                "null"
            } else {
                "undefined"
            };
            return Err(type_error(format!(
                "Cannot read properties of {name} (reading 'length')"
            )));
        }
        Value::Array(items) => items.len() as f64,
        Value::Object(members) => members.get("length").map_or(f64::NAN, numeric),
        _ => 0.0,
    };
    if length > 0.0 {
        return Err(type_error("text.charCodeAt is not a function"));
    }
    Ok(empty)
}

/// [`embed_with_provenance`] of an entry's content, which a stored row can hold as any value.
pub(crate) async fn embed_entry(
    config: UnifiedMemoryConfig,
    entry: EntryRef,
) -> Result<ProvenancedEmbedding, AppError> {
    let (text, other) = {
        let held = entry.borrow();
        (held.base.content.clone(), kept(&held, "content").cloned())
    };
    let Some(content) = other else {
        return embed_with_provenance(config, text).await;
    };
    if config.embedding_provider.is_some() {
        refusal_passes().await;
        provider_failed(&refused_content(&content));
    }
    Ok(ProvenancedEmbedding {
        embedding: histogram_of_other(&config, &content)?,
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
