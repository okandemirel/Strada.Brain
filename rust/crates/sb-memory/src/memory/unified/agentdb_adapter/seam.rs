//! What the adapter asks of the memory behind it.

use std::rc::Rc;

use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::memory_interface::RetrievalOptions;
use sb_contracts::memory::unified::unified_memory_interface::{
    HnswHealth, HybridOptions, MemoryTier, NewUnifiedEntry, UnifiedMemoryQuery, UnifiedMemoryStats,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;

use super::super::agentdb_memory::AgentDbMemory;
use super::super::agentdb_retrieval::Hit;
use super::super::agentdb_sqlite::EntryRef;
use super::super::task_execution_store::TaskExecutionStore;
use super::super::user_profile_store::UserProfileStore;

type Pending<T> = LocalFuture<'static, Result<T, AppError>>;

/// The members of `AgentDBMemory` the adapter uses. Each `async` one is called by starting its
/// future.
pub trait AdaptedMemory: Clone + 'static {
    fn initialize(&self) -> Pending<()>;
    fn shutdown(&self) -> Pending<()>;
    fn retrieve(&self, query: &JsString, options: &RetrievalOptions) -> Pending<Vec<Hit>>;
    fn retrieve_semantic(&self, query: &JsString, options: UnifiedMemoryQuery)
    -> Pending<Vec<Hit>>;
    fn retrieve_hybrid(&self, query: &JsString, options: HybridOptions) -> Pending<Vec<Hit>>;
    fn cache_analysis(&self, analysis: StradaProjectAnalysis, project_path: String) -> Pending<()>;
    fn get_cached_analysis(
        &self,
        project_path: &str,
        max_age_ms: Option<f64>,
    ) -> Pending<Option<Rc<StradaProjectAnalysis>>>;
    fn store_entry(&self, entry: NewUnifiedEntry) -> Pending<EntryRef>;
    fn get_by_tier(&self, tier: MemoryTier) -> Pending<Vec<EntryRef>>;
    fn get_stats(&self) -> Result<UnifiedMemoryStats, AppError>;
    fn get_index_health(&self) -> Result<HnswHealth, AppError>;
    fn get_user_profile_store(&self) -> Option<Rc<UserProfileStore>>;
    fn get_task_execution_store(&self) -> Option<Rc<TaskExecutionStore>>;
}

impl AdaptedMemory for AgentDbMemory {
    fn initialize(&self) -> Pending<()> {
        let this = self.clone();
        Box::pin(async move { AgentDbMemory::initialize(&this).await })
    }

    fn shutdown(&self) -> Pending<()> {
        let this = self.clone();
        Box::pin(async move { AgentDbMemory::shutdown(&this).await })
    }

    fn retrieve(&self, query: &JsString, options: &RetrievalOptions) -> Pending<Vec<Hit>> {
        AgentDbMemory::retrieve(self, query, options)
    }

    fn retrieve_semantic(
        &self,
        query: &JsString,
        options: UnifiedMemoryQuery,
    ) -> Pending<Vec<Hit>> {
        AgentDbMemory::retrieve_semantic(self, query, options)
    }

    fn retrieve_hybrid(&self, query: &JsString, options: HybridOptions) -> Pending<Vec<Hit>> {
        let found = AgentDbMemory::retrieve_hybrid(self, query, Some(options));
        Box::pin(async move { Ok(found.await) })
    }

    fn cache_analysis(&self, analysis: StradaProjectAnalysis, project_path: String) -> Pending<()> {
        let this = self.clone();
        Box::pin(async move { AgentDbMemory::cache_analysis(&this, analysis, &project_path).await })
    }

    fn get_cached_analysis(
        &self,
        project_path: &str,
        max_age_ms: Option<f64>,
    ) -> Pending<Option<Rc<StradaProjectAnalysis>>> {
        let (this, path) = (self.clone(), project_path.to_owned());
        Box::pin(async move { Ok(this.get_cached_analysis(&path, max_age_ms).await) })
    }

    fn store_entry(&self, entry: NewUnifiedEntry) -> Pending<EntryRef> {
        let this = self.clone();
        Box::pin(async move { AgentDbMemory::store_entry(&this, entry).await })
    }

    fn get_by_tier(&self, tier: MemoryTier) -> Pending<Vec<EntryRef>> {
        let this = self.clone();
        Box::pin(async move { Ok(AgentDbMemory::get_by_tier(&this, tier, None).await) })
    }

    fn get_stats(&self) -> Result<UnifiedMemoryStats, AppError> {
        AgentDbMemory::get_stats(self)
    }

    fn get_index_health(&self) -> Result<HnswHealth, AppError> {
        AgentDbMemory::get_index_health(self)
    }

    fn get_user_profile_store(&self) -> Option<Rc<UserProfileStore>> {
        AgentDbMemory::get_user_profile_store(self)
    }

    fn get_task_execution_store(&self) -> Option<Rc<TaskExecutionStore>> {
        AgentDbMemory::get_task_execution_store(self)
    }
}
