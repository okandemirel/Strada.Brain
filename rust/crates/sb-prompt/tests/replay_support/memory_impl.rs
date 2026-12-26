//! `IMemoryManager` for the replayed stand-in: the two calls the prompt makes.

use sb_contracts::AppError;
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::entry::{ConversationMemoryEntry, MemoryEntry, NewMemoryEntry};
use sb_contracts::memory::manager::{
    CacheAnalysisOptions, ChatHistoryOptions, Compaction, ExportOptions, IMemoryManager,
    MemoryHealth, MemoryResult, MemoryStats, Pagination, StoreConversationOptions,
    StoreErrorContext, StoreErrorOptions, StoreNoteOptions,
};
use sb_contracts::memory::query::{
    ChatSearchOptions, PaginatedRetrievalResult, RetrievalOptions, RetrievalResult,
    SemanticSearchOptions,
};
use sb_js::JsString;
use sb_js::json::Object;

use super::Memory;

#[async_trait::async_trait(?Send)]
impl IMemoryManager for Memory {
    async fn initialize(&self) -> Result<MemoryResult<()>, AppError> {
        unimplemented!("initialize")
    }

    async fn shutdown(&self) -> Result<MemoryResult<()>, AppError> {
        unimplemented!("shutdown")
    }

    async fn cache_analysis(
        &self,
        _analysis: StradaProjectAnalysis,
        _project_path: &str,
        _options: Option<CacheAnalysisOptions>,
    ) -> Result<MemoryResult<()>, AppError> {
        unimplemented!("cache_analysis")
    }

    async fn get_cached_analysis(
        &self,
        project_path: &str,
        _max_age_ms: Option<f64>,
    ) -> Result<MemoryResult<Option<StradaProjectAnalysis>>, AppError> {
        self.cached_analysis(project_path)
    }

    async fn invalidate_analysis(&self, _project_path: &str) -> Result<MemoryResult<()>, AppError> {
        unimplemented!("invalidate_analysis")
    }

    async fn store_conversation(
        &self,
        _chat_id: &str,
        _summary: &JsString,
        _options: Option<StoreConversationOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unimplemented!("store_conversation")
    }

    async fn get_chat_history(
        &self,
        _chat_id: &str,
        _options: Option<ChatHistoryOptions>,
    ) -> Result<MemoryResult<Vec<ConversationMemoryEntry>>, AppError> {
        unimplemented!("get_chat_history")
    }

    async fn store_note(
        &self,
        _content: &JsString,
        _options: Option<StoreNoteOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unimplemented!("store_note")
    }

    async fn store_error(
        &self,
        _error: &AppError,
        _context: StoreErrorContext,
        _options: Option<StoreErrorOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unimplemented!("store_error")
    }

    async fn resolve_error(
        &self,
        _id: &str,
        _resolution: &JsString,
    ) -> Result<MemoryResult<()>, AppError> {
        unimplemented!("resolve_error")
    }

    async fn store_entry(
        &self,
        _entry: NewMemoryEntry,
    ) -> Result<MemoryResult<MemoryEntry>, AppError> {
        unimplemented!("store_entry")
    }

    async fn get_entry(&self, _id: &str) -> Result<MemoryResult<Option<MemoryEntry>>, AppError> {
        unimplemented!("get_entry")
    }

    async fn update_entry(
        &self,
        _id: &str,
        _updates: Object,
    ) -> Result<MemoryResult<MemoryEntry>, AppError> {
        unimplemented!("update_entry")
    }

    async fn delete_entry(&self, _id: &str) -> Result<MemoryResult<bool>, AppError> {
        unimplemented!("delete_entry")
    }

    async fn retrieve(
        &self,
        options: RetrievalOptions,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        self.retrieved(options)
    }

    async fn retrieve_paginated(
        &self,
        _options: RetrievalOptions,
        _pagination: Pagination,
    ) -> Result<MemoryResult<PaginatedRetrievalResult>, AppError> {
        unimplemented!("retrieve_paginated")
    }

    async fn retrieve_semantic(
        &self,
        _query: &JsString,
        _options: Option<SemanticSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        unimplemented!("retrieve_semantic")
    }

    async fn retrieve_from_chat(
        &self,
        _chat_id: &str,
        _options: Option<ChatSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult<ConversationMemoryEntry>>>, AppError> {
        unimplemented!("retrieve_from_chat")
    }

    async fn archive_old_entries(&self, _before: f64) -> Result<MemoryResult<f64>, AppError> {
        unimplemented!("archive_old_entries")
    }

    async fn compact(&self) -> Result<MemoryResult<Compaction>, AppError> {
        unimplemented!("compact")
    }

    fn get_stats(&self) -> Result<MemoryStats, AppError> {
        unimplemented!("get_stats")
    }

    fn get_health(&self) -> Result<MemoryHealth, AppError> {
        unimplemented!("get_health")
    }

    async fn export(
        &self,
        _options: Option<ExportOptions>,
    ) -> Result<MemoryResult<Object>, AppError> {
        unimplemented!("export")
    }

    async fn import(&self, _data: Object) -> Result<MemoryResult<f64>, AppError> {
        unimplemented!("import")
    }
}
