//! The interfaces of `rag/rag.interface.ts`.

use std::rc::Rc;

use sb_js::JsString;
use sb_rt::AbortSignal;

use super::types::{
    ContextBudget, EmbeddingBatch, EmbeddingUsage, FormattedContext, IndexedFile, IndexingProgress,
    IndexingStats, SearchOptions, SearchResult, VectorEntry, VectorSearchHit, VectorStoreStats,
};
use crate::{AppError, LocalFuture};

#[async_trait::async_trait(?Send)]
pub trait IVectorStore {
    async fn initialize(&self) -> Result<(), AppError>;

    async fn shutdown(&self) -> Result<(), AppError>;

    /// Adds or updates.
    async fn upsert(&self, entries: Vec<VectorEntry>) -> Result<(), AppError>;

    async fn remove(&self, ids: Vec<String>) -> Result<(), AppError>;

    async fn remove_by_file(&self, file_path: &str) -> Result<(), AppError>;

    async fn search(
        &self,
        query_vector: &[f64],
        top_k: f64,
    ) -> Result<Vec<VectorSearchHit>, AppError>;

    fn count(&self) -> Result<f64, AppError>;

    fn has(&self, id: &str) -> Result<bool, AppError>;

    fn get_file_chunk_ids(&self, file_path: &str) -> Result<Vec<String>, AppError>;

    /// `listIndexedFiles?()`: `None` when the store has none, which forces a full re-index.
    fn list_indexed_files(&self) -> Option<Result<Vec<IndexedFile>, AppError>> {
        None
    }

    /// `getStats?()`.
    fn get_stats(&self) -> Option<Result<VectorStoreStats, AppError>> {
        None
    }
}

/// A batch in which a vector, or the whole list, may be missing from the provider's answer.
#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddingReply {
    /// Nothing for a text whose vector is missing. The error is what reading the length of a
    /// missing list throws.
    pub embeddings: Result<Vec<Option<Vec<f64>>>, AppError>,
    pub usage: EmbeddingUsage,
}

#[async_trait::async_trait(?Send)]
pub trait IEmbeddingProvider {
    fn name(&self) -> String;

    fn dimensions(&self) -> f64;

    fn max_input_length(&self) -> Option<f64> {
        None
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError>;

    /// `embed`, for a caller that tells a missing vector from an empty one.
    async fn embed_reply(&self, texts: Vec<JsString>) -> Result<EmbeddingReply, AppError> {
        let batch = self.embed(texts).await?;
        Ok(EmbeddingReply {
            embeddings: Ok(batch.embeddings.into_iter().map(Some).collect()),
            usage: batch.usage,
        })
    }

    /// `embedOne?()`.
    fn embed_one(&self, text: JsString) -> Option<LocalFuture<'_, Result<Vec<f64>, AppError>>> {
        let _ = text;
        None
    }
}

#[derive(Clone, Default)]
pub struct IndexProjectOptions {
    pub on_progress: Option<Rc<dyn Fn(IndexingProgress)>>,
    pub signal: Option<AbortSignal>,
}

#[async_trait::async_trait(?Send)]
pub trait IRAGPipeline {
    async fn initialize(&self) -> Result<(), AppError>;

    async fn shutdown(&self) -> Result<(), AppError>;

    async fn index_file(&self, file_path: &str, content: &str) -> Result<f64, AppError>;

    async fn remove_file(&self, file_path: &str) -> Result<(), AppError>;

    async fn index_project(
        &self,
        project_path: &str,
        options: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError>;

    async fn search(
        &self,
        query: &JsString,
        options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError>;

    fn format_context(
        &self,
        results: &[SearchResult],
        budget: Option<&ContextBudget>,
    ) -> Result<JsString, AppError>;

    /// `formatContextWithSpans?()`: `None` when the pipeline has none; the caller then treats
    /// every result as included.
    fn format_context_with_spans(
        &self,
        results: &[SearchResult],
        budget: Option<&ContextBudget>,
    ) -> Option<Result<FormattedContext, AppError>> {
        let _ = (results, budget);
        None
    }

    /// The most tokens of context one turn may take; the caller's default is 4000.
    fn context_max_tokens(&self) -> Option<f64> {
        None
    }

    fn get_stats(&self) -> Result<IndexingStats, AppError>;
}
