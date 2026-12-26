//! The real vector store without its measured search time, which is the machine's: above 10 ms the
//! memory calls the index unhealthy.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::types::VectorEntry;
use sb_memory::memory::unified::agentdb_memory::{AgentDbMemory, OpenStore};
use sb_memory::memory::unified::agentdb_vector::{
    MemoryVectorStore, SearchHit, StoreFuture, open_agent_db_hnsw_store,
};
use sb_memory::memory::unified::memory_store::AgentStore;
use sb_retrieval::rag::hnsw::hnsw_vector_store::HnswStats;
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;

struct Unmeasured(Rc<dyn AgentStore>);

impl MemoryVectorStore for Unmeasured {
    fn has(&self, id: &str) -> bool {
        self.0.has(id)
    }
    fn upsert(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        self.0.upsert(entries)
    }
    fn remove(&self, ids: Vec<String>) -> StoreFuture<()> {
        self.0.remove(ids)
    }
    fn search(&self, query: &[f64], top_k: f64) -> StoreFuture<Vec<SearchHit>> {
        self.0.search(query, top_k)
    }
    fn can_reset_dimensions(&self) -> bool {
        self.0.can_reset_dimensions()
    }
    fn reset_dimensions(&self, dimensions: f64) -> Result<(), AppError> {
        self.0.reset_dimensions(dimensions)
    }
    fn set_write_serializer(&self, mutex: Rc<HnswWriteMutex>) {
        self.0.set_write_serializer(mutex);
    }
}

impl AgentStore for Unmeasured {
    fn replace_all(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        self.0.replace_all(entries)
    }
    fn shutdown(&self) -> StoreFuture<()> {
        self.0.shutdown()
    }
    fn count(&self) -> Option<Result<f64, AppError>> {
        self.0.count()
    }
    fn dimensions(&self) -> Option<f64> {
        self.0.dimensions()
    }
    fn hnsw_stats(&self) -> Result<Option<HnswStats>, AppError> {
        Ok(self.0.hnsw_stats()?.map(|stats| HnswStats {
            avg_search_time_ms: 0.0,
            ..stats
        }))
    }
}

/// The memory, opening its store without the measured time.
pub fn unmeasured(memory: AgentDbMemory) -> AgentDbMemory {
    let open: OpenStore = Rc::new(|path, config| {
        Box::pin(async move {
            let store = open_agent_db_hnsw_store(path, config).await?;
            Ok(Rc::new(Unmeasured(Rc::new(store))) as Rc<dyn AgentStore>)
        })
    });
    memory.set_store_opener(open);
    memory
}
