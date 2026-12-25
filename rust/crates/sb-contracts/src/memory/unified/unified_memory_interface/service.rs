//! The unified memory interface. As in [`IMemoryManager`](crate::memory::manager::IMemoryManager),
//! the outer `Err` is a rejection and the inner one an error result.

use sb_js::JsString;

use super::{
    HnswHealth, HybridOptions, MemoryTier, MigrationStatus, NewUnifiedEntry, UnifiedMemoryQuery,
    UnifiedMemoryStats,
};
use crate::AppError;
use crate::intelligence::strada_analyzer::StradaProjectAnalysis;
use crate::memory::entry::{MemoryEntry, MemoryOwnershipOptions};
use crate::memory::manager::{Compaction, MemoryResult};
use crate::memory::query::{RetrievalOptions, RetrievalResult};

#[async_trait::async_trait(?Send)]
pub trait IUnifiedMemory {
    async fn initialize(&self) -> Result<MemoryResult<()>, AppError>;

    async fn shutdown(&self) -> Result<MemoryResult<()>, AppError>;

    async fn cache_analysis(
        &self,
        analysis: StradaProjectAnalysis,
        project_path: &str,
    ) -> Result<MemoryResult<()>, AppError>;

    async fn get_cached_analysis(
        &self,
        project_path: &str,
        max_age_ms: Option<f64>,
    ) -> Result<Option<StradaProjectAnalysis>, AppError>;

    async fn store_conversation(
        &self,
        chat_id: &str,
        summary: &JsString,
        tags: Option<Vec<JsString>>,
        tier: Option<MemoryTier>,
    ) -> Result<MemoryEntry, AppError>;

    async fn store_note(
        &self,
        content: &JsString,
        tags: Option<Vec<JsString>>,
        tier: Option<MemoryTier>,
        ownership: Option<MemoryOwnershipOptions>,
    ) -> Result<MemoryEntry, AppError>;

    async fn store_entry(
        &self,
        entry: NewUnifiedEntry,
    ) -> Result<MemoryResult<MemoryEntry>, AppError>;

    async fn store_entries(
        &self,
        entries: Vec<NewUnifiedEntry>,
    ) -> Result<MemoryResult<Vec<String>>, AppError>;

    /// Text search.
    async fn retrieve(
        &self,
        query: &JsString,
        options: Option<RetrievalOptions>,
    ) -> Result<Vec<RetrievalResult>, AppError>;

    async fn retrieve_semantic(
        &self,
        query: &JsString,
        options: Option<UnifiedMemoryQuery>,
    ) -> Result<Vec<RetrievalResult>, AppError>;

    async fn retrieve_by_embedding(
        &self,
        embedding: Vec<f64>,
        options: Option<UnifiedMemoryQuery>,
    ) -> Result<Vec<RetrievalResult>, AppError>;

    async fn retrieve_hybrid(
        &self,
        query: &JsString,
        options: Option<HybridOptions>,
    ) -> Result<Vec<RetrievalResult>, AppError>;

    /// Chronological.
    async fn get_chat_history(
        &self,
        chat_id: &str,
        limit: Option<f64>,
    ) -> Result<Vec<MemoryEntry>, AppError>;

    async fn get_by_tier(
        &self,
        tier: MemoryTier,
        limit: Option<f64>,
    ) -> Result<Vec<MemoryEntry>, AppError>;

    async fn get_by_id(&self, id: &str) -> Result<MemoryResult<Option<MemoryEntry>>, AppError>;

    async fn promote_entry(
        &self,
        id: &str,
        new_tier: MemoryTier,
    ) -> Result<MemoryResult<MemoryEntry>, AppError>;

    async fn demote_entry(
        &self,
        id: &str,
        new_tier: MemoryTier,
    ) -> Result<MemoryResult<MemoryEntry>, AppError>;

    async fn update_importance(
        &self,
        id: &str,
        importance: f64,
    ) -> Result<MemoryResult<MemoryEntry>, AppError>;

    async fn touch(&self, id: &str) -> Result<MemoryResult<()>, AppError>;

    async fn cleanup_expired(&self) -> Result<f64, AppError>;

    async fn compact(&self) -> Result<Compaction, AppError>;

    async fn delete(&self, id: &str) -> Result<MemoryResult<bool>, AppError>;

    fn get_stats(&self) -> Result<UnifiedMemoryStats, AppError>;

    fn get_migration_status(&self) -> Result<MigrationStatus, AppError>;

    async fn rebuild_index(&self) -> Result<MemoryResult<()>, AppError>;

    fn get_index_health(&self) -> Result<HnswHealth, AppError>;

    async fn optimize_index(&self) -> Result<MemoryResult<()>, AppError>;
}
