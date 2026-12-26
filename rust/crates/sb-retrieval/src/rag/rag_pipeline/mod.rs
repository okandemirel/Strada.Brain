//! `rag/rag-pipeline.ts`: the index of a project's C# code. [`indexer`] chunks, embeds and
//! stores files, [`retriever`] searches and reranks, [`context_format`] renders what was found
//! within a token budget, and [`store_factory`] opens the store and learns what it holds.
//!
//! Indexing walks the project's `*.cs` files, skips those whose content hash is unchanged, chunks
//! the rest, embeds a file's chunks in one batch and writes them to one store: the HNSW index
//! when the pipeline was given a [`FileVectorStore`](crate::rag::vector_store::FileVectorStore)
//! and may use it, else the given store. Searching embeds the query, takes `top_k` times the
//! candidate multiplier (3) from the store, filters by kind and file pattern, reranks (vector
//! similarity 60%, keywords 25%, structure 15%), and keeps what reaches `min_score` (0.15) up to
//! `top_k` (8).

pub mod context_format;
pub mod indexer;
pub mod retriever;
pub mod store_factory;

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::{LinkedHashMap, LinkedHashSet};
use sb_contracts::AppError;
use sb_contracts::rag::traits::{
    IEmbeddingProvider, IRAGPipeline, IVectorStore, IndexProjectOptions,
};
use sb_contracts::rag::types::{
    ContextBudget, FormattedContext, IndexingStats, SearchOptions, SearchResult,
};
use sb_js::JsString;
use sb_log::{Logger, get_logger};
use sb_rt::{Task, start};

use crate::rag::error::StoreError;
pub use store_factory::CodeStore;

/// What a caller sets of the HNSW index.
#[derive(Clone, Copy, Debug, Default)]
pub struct HnswOverrides {
    pub m: Option<f64>,
    pub ef_construction: Option<f64>,
    pub ef_search: Option<f64>,
    pub max_elements: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RAGPipelineConfig {
    /// Default: true.
    pub use_hnsw: Option<bool>,
    pub hnsw_config: HnswOverrides,
    /// `RAG_CONTEXT_MAX_TOKENS`: the budget of an unbudgeted format call. Default 4000.
    pub context_max_tokens: Option<f64>,
}

struct State {
    use_hnsw: bool,
    hnsw_store: Option<Rc<dyn IVectorStore>>,
    /// File path to the content hash of the version last indexed.
    file_hashes: LinkedHashMap<String, String>,
    /// Every project root that was walked; chunk paths sit under these.
    indexed_roots: LinkedHashSet<String>,
    /// One update of a file at a time, in the order they were asked for: the number of the last
    /// one and what settles when it has.
    file_updates: LinkedHashMap<String, (u64, Task<()>)>,
    /// Per file, the number of the last update asked for it.
    last_asked: LinkedHashMap<String, u64>,
    asked: u64,
}

struct Inner {
    embedding_provider: Rc<dyn IEmbeddingProvider>,
    vector_store: CodeStore,
    config: RAGPipelineConfig,
    state: RefCell<State>,
    /// What the last walk found; the trait asks for it.
    stats: RefCell<IndexingStats>,
}

/// A handle; clones are one pipeline.
#[derive(Clone)]
pub struct RAGPipeline(Rc<Inner>);

fn logger() -> Result<&'static Logger, AppError> {
    get_logger().map_err(|error| AppError::new(error.to_string()))
}

fn logged(result: Result<(), sb_js::JsError>) -> Result<(), AppError> {
    result.map_err(|error| AppError::from(StoreError::from(error)))
}

impl RAGPipeline {
    pub fn new(
        embedding_provider: Rc<dyn IEmbeddingProvider>,
        vector_store: CodeStore,
        config: RAGPipelineConfig,
    ) -> Self {
        let use_hnsw = config.use_hnsw.unwrap_or(true)
            && crate::rag::hnsw::hnsw_vector_store::is_hnsw_available();
        RAGPipeline(Rc::new(Inner {
            embedding_provider,
            vector_store,
            config,
            state: RefCell::new(State {
                use_hnsw,
                hnsw_store: None,
                file_hashes: LinkedHashMap::new(),
                indexed_roots: LinkedHashSet::new(),
                file_updates: LinkedHashMap::new(),
                last_asked: LinkedHashMap::new(),
                asked: 0,
            }),
            stats: RefCell::new(IndexingStats {
                total_files: 0.0,
                total_chunks: 0.0,
                indexed_at: sb_rt::date_now(),
                duration_ms: 0.0,
                changed_files: 0.0,
                errors: Vec::new(),
            }),
        }))
    }

    pub fn context_max_tokens(&self) -> f64 {
        self.0
            .config
            .context_max_tokens
            .unwrap_or(context_format::DEFAULT_MAX_TOKENS)
    }

    pub fn is_using_hnsw(&self) -> bool {
        let state = self.0.state.borrow();
        state.use_hnsw && state.hnsw_store.is_some()
    }

    /// `this.hnswStore ?? this.vectorStore`.
    fn store(&self) -> Rc<dyn IVectorStore> {
        let hnsw = self.0.state.borrow().hnsw_store.clone();
        hnsw.unwrap_or_else(|| self.0.vector_store.as_store())
    }
}

#[async_trait::async_trait(?Send)]
impl IRAGPipeline for RAGPipeline {
    async fn initialize(&self) -> Result<(), AppError> {
        self.open().await
    }

    async fn shutdown(&self) -> Result<(), AppError> {
        let store = self.store();
        start(async move { store.shutdown().await }).await
    }

    async fn index_file(&self, file_path: &str, content: &str) -> Result<f64, AppError> {
        self.index_one(file_path, content).await
    }

    async fn remove_file(&self, file_path: &str) -> Result<(), AppError> {
        self.remove_one(file_path).await
    }

    async fn index_project(
        &self,
        project_path: &str,
        _options: Option<IndexProjectOptions>,
    ) -> Result<IndexingStats, AppError> {
        self.index_walk(project_path).await
    }

    async fn search(
        &self,
        query: &JsString,
        options: Option<SearchOptions>,
    ) -> Result<Vec<SearchResult>, AppError> {
        self.search_code(query, options.unwrap_or_default()).await
    }

    fn format_context(
        &self,
        results: &[SearchResult],
        budget: Option<&ContextBudget>,
    ) -> Result<JsString, AppError> {
        Ok(self.spans(results, budget)?.text)
    }

    fn format_context_with_spans(
        &self,
        results: &[SearchResult],
        budget: Option<&ContextBudget>,
    ) -> Option<Result<FormattedContext, AppError>> {
        Some(self.spans(results, budget))
    }

    fn context_max_tokens(&self) -> Option<f64> {
        Some(RAGPipeline::context_max_tokens(self))
    }

    fn get_stats(&self) -> Result<IndexingStats, AppError> {
        Ok(self.0.stats.borrow().clone())
    }
}
