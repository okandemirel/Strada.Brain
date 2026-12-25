//! `vault/embedding-adapter.ts`.

use std::rc::Rc;

use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::{Meta, get_logger_safe};
use sb_rt::start;

use super::env_helpers::parse_positive_int_env;

/// What embeds texts.
pub trait EmbeddingProvider {
    fn model(&self) -> String;

    fn dim(&self) -> f64;

    fn embed(&self, texts: Vec<JsString>) -> LocalFuture<'static, Result<Vec<Vec<f32>>, AppError>>;
}

/// One answer of [`VectorStore::search`].
#[derive(Clone, Debug, PartialEq)]
pub struct VectorHit {
    pub id: f64,
    pub score: f64,
    pub payload: Option<Value>,
}

/// Where the vectors go.
pub trait VectorStore {
    fn add(&self, vector: Vec<f32>, payload: Value) -> Result<f64, AppError>;

    fn remove(&self, id: f64) -> Result<(), AppError>;

    fn search(&self, vector: Vec<f32>, k: f64) -> Result<Vec<VectorHit>, AppError>;

    fn clear(&self) -> Result<(), AppError>;

    /// `true` only for a backend whose `search` honours the query vector. Otherwise the vault
    /// neither embeds nor searches.
    fn semantic(&self) -> Option<bool> {
        None
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChunkToEmbed {
    pub chunk_id: String,
    pub content: JsString,
}

/// `EmbeddingBatchMismatchError`: a provider gave another number of vectors than it got texts.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error(
    "EmbeddingProvider contract violation: got {actual} vectors for {expected} chunks (sub-batch {}/{batch_total})",
    batch_index + 1.0
)]
pub struct EmbeddingBatchMismatchError {
    pub expected: f64,
    pub actual: f64,
    pub batch_index: f64,
    pub batch_total: f64,
}

impl EmbeddingBatchMismatchError {
    pub const NAME: &'static str = "EmbeddingBatchMismatchError";
}

impl From<EmbeddingBatchMismatchError> for AppError {
    fn from(error: EmbeddingBatchMismatchError) -> Self {
        let mut out = AppError::new(error.to_string());
        out.name = EmbeddingBatchMismatchError::NAME.to_owned();
        out
    }
}

const DEFAULT_EMBEDDING_BATCH_SIZE: f64 = 256.0;
/// Over this many bytes of buffered vectors a warning is logged.
const VECTOR_BUFFER_WARN_BYTES: f64 = (50 * 1024 * 1024) as f64;

/// The given size, else `VAULT_EMBED_BATCH_SIZE`, else 256.
fn resolve_batch_size(explicit: Option<f64>) -> f64 {
    match explicit {
        Some(size) if size.is_finite() && size > 0.0 => size.floor(),
        _ => parse_positive_int_env("VAULT_EMBED_BATCH_SIZE", DEFAULT_EMBEDDING_BATCH_SIZE),
    }
}

/// `slice(start, start + batch_size)` of a list.
fn batch<T>(items: &[T], start: f64, size: f64) -> &[T] {
    let len = items.len() as f64;
    let at = |n: f64| if n.is_nan() { 0 } else { n.min(len) as usize };
    items.get(at(start)..at(start + size)).unwrap_or_default()
}

pub struct EmbeddingAdapter {
    pub provider: Rc<dyn EmbeddingProvider>,
    pub store: Rc<dyn VectorStore>,
    batch_size: f64,
}

impl EmbeddingAdapter {
    /// `batch_size` is the `batchSize` option.
    pub fn new(
        provider: Rc<dyn EmbeddingProvider>,
        store: Rc<dyn VectorStore>,
        batch_size: Option<f64>,
    ) -> Self {
        Self {
            provider,
            store,
            batch_size: resolve_batch_size(batch_size),
        }
    }

    /// Embeds every chunk, and only when all sub-batches came out right adds the vectors, so
    /// that a mismatch leaves the store as it was. Gives the id of each chunk.
    pub async fn upsert_batch(&self, chunks: &[ChunkToEmbed]) -> Result<Object, AppError> {
        if chunks.is_empty() {
            return Ok(Object::new());
        }
        let batch_size = self.batch_size;
        let batch_total = (chunks.len() as f64 / batch_size).ceil();

        let dim = self.provider.dim();
        let estimated_peak_bytes = chunks.len() as f64 * dim * 4.0;
        if estimated_peak_bytes > VECTOR_BUFFER_WARN_BYTES {
            let mut meta = Meta::new();
            meta.insert("op", "embed-batch-memory");
            meta.insert("estimatedPeakBytes", estimated_peak_bytes);
            meta.insert("softLimitBytes", VECTOR_BUFFER_WARN_BYTES);
            meta.insert("chunkCount", chunks.len() as f64);
            meta.insert("dim", dim);
            meta.insert("batchSize", batch_size);
            meta.insert(
                "hint",
                "lower VAULT_EMBED_BATCH_SIZE or reduce the upstream chunk count to bound memory",
            );
            let _ = get_logger_safe().warn(
                "[EmbeddingAdapter] vector buffer estimate exceeds soft limit",
                Some(meta),
            );
        }

        let mut pending = Vec::new();
        let mut batch_index = 0.0;
        while batch_index < batch_total {
            let slice = batch(chunks, batch_index * batch_size, batch_size);
            let texts = slice.iter().map(|c| c.content.clone()).collect();
            let vectors = start(self.provider.embed(texts)).await?;
            let mut meta = Meta::new();
            meta.insert("op", "embed-batch");
            meta.insert("chunkCount", slice.len() as f64);
            meta.insert("batchIndex", batch_index);
            meta.insert("batchTotal", batch_total);
            let _ = get_logger_safe().debug("[EmbeddingAdapter] embed sub-batch", Some(meta));
            if vectors.len() != slice.len() {
                return Err(EmbeddingBatchMismatchError {
                    expected: slice.len() as f64,
                    actual: vectors.len() as f64,
                    batch_index,
                    batch_total,
                }
                .into());
            }
            pending.extend(slice.iter().map(|c| c.chunk_id.as_str()).zip(vectors));
            batch_index += 1.0;
        }

        let mut out = Object::new();
        for (chunk_id, vector) in pending {
            let mut payload = Object::new();
            payload.insert("chunkId", chunk_id);
            let id = self.store.add(vector, Value::Object(payload))?;
            if chunk_id != "__proto__" {
                out.insert(chunk_id, id);
            }
        }
        Ok(out)
    }

    pub fn remove(&self, hnsw_id: f64) -> Result<(), AppError> {
        self.store.remove(hnsw_id)
    }

    /// Whether the store is a real semantic backend.
    pub fn is_semantic(&self) -> bool {
        self.store.semantic() == Some(true)
    }

    /// Embeds the query and searches. Any failure gives no hits, so that the lexical results
    /// stand.
    pub async fn search(&self, query: &JsString, top_k: f64) -> Vec<VectorHit> {
        let found = match start(self.provider.embed(vec![query.clone()])).await {
            Ok(vectors) => match vectors.into_iter().next() {
                Some(vector) => self.store.search(vector, top_k),
                None => Ok(Vec::new()),
            },
            Err(error) => Err(error),
        };
        found.unwrap_or_else(|error| {
            let mut meta = Meta::new();
            meta.insert("op", "embed-search");
            meta.insert("error", error.message);
            let _ = get_logger_safe().debug(
                "[EmbeddingAdapter] semantic search skipped (embed/search failed)",
                Some(meta),
            );
            Vec::new()
        })
    }
}
