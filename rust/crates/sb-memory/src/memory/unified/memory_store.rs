//! What the memory and its retrieval ask of the vector store beyond what the rebuild and
//! re-embed helpers do ([`MemoryVectorStore`]).

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::types::VectorEntry;
use sb_retrieval::rag::hnsw::hnsw_vector_store::{HnswStats, HnswVectorStore};

use super::agentdb_vector::{MemoryVectorStore, StoreFuture};

/// The callers `start` each future at the call.
pub trait AgentStore: MemoryVectorStore {
    fn replace_all(&self, entries: Vec<VectorEntry>) -> StoreFuture<()>;
    fn shutdown(&self) -> StoreFuture<()>;
    /// `count()`, which a store may not have.
    fn count(&self) -> Option<Result<f64, AppError>>;
    /// `dimensions`, when the store reports one.
    fn dimensions(&self) -> Option<f64>;
    /// `getHNSWStats()`.
    fn hnsw_stats(&self) -> Result<Option<HnswStats>, AppError>;
}

impl AgentStore for HnswVectorStore {
    fn replace_all(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        let store = self.clone();
        Box::pin(async move { Ok(HnswVectorStore::replace_all(&store, entries).await?) })
    }

    fn shutdown(&self) -> StoreFuture<()> {
        let store = self.clone();
        Box::pin(async move { Ok(HnswVectorStore::shutdown(&store).await?) })
    }

    fn count(&self) -> Option<Result<f64, AppError>> {
        Some(Ok(HnswVectorStore::count(self)))
    }

    fn dimensions(&self) -> Option<f64> {
        Some(HnswVectorStore::dimensions(self))
    }

    fn hnsw_stats(&self) -> Result<Option<HnswStats>, AppError> {
        Ok(Some(self.get_hnsw_stats()?))
    }
}

/// The store as the helpers of `agentdb-vector.ts` take it.
pub(crate) fn as_vector_store(store: Rc<dyn AgentStore>) -> Rc<dyn MemoryVectorStore> {
    store
}

/// A JavaScript error of V8's own, as a collaborator's caller sees it.
pub(crate) fn js_thrown(error: sb_js::JsError) -> AppError {
    let mut thrown = AppError::new(error.message);
    thrown.name = super::kind_name(error.kind).to_owned();
    thrown
}
