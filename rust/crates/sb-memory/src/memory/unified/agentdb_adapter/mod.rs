//! `memory/unified/agentdb-adapter.ts`: the AgentDB memory seen as the orchestrator's memory
//! manager. It is the backend the bootstrap wires; the file store serves only when this one
//! fails to start.
//!
//! The members of [`IMemoryManager`] that nothing calls are not ported; they panic (see the
//! port record). The original has no `getDecayStats`, so the trait's `None` stands.

mod entry_codec;
mod health;
mod query;
mod seam;

pub use entry_codec::{importance_to_score, is_memory_importance};
pub use seam::AdaptedMemory;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::memory_interface::{
    CacheAnalysisOptions, ChatHistoryOptions, ChatSearchOptions, Compaction,
    ConversationMemoryEntry, ExportOptions, IMemoryManager, MemoryEntry, MemoryEntryBody,
    MemoryHealth, MemoryImportance, MemoryResult, MemoryStats, NewMemoryEntry,
    PaginatedRetrievalResult, Pagination, RetrievalOptions, RetrievalResult, SemanticSearchOptions,
    StoreConversationOptions, StoreErrorContext, StoreErrorOptions, StoreNoteOptions,
};
use sb_contracts::memory::unified::unified_memory_interface::{
    MemoryTier, NewUnifiedEntry, UnifiedMemoryStats, UnifiedState,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::{start, yield_now};

use super::agentdb_memory::AgentDbMemory;
use super::task_execution_store::TaskExecutionStore;
use super::user_profile_store::UserProfileStore;

/// `AgentDBAdapter`. A clone is the same adapter.
#[derive(Clone)]
pub struct AgentDbAdapter<M: AdaptedMemory = AgentDbMemory> {
    agentdb: M,
}

impl<M: AdaptedMemory> AgentDbAdapter<M> {
    pub fn new(agentdb: M) -> Self {
        AgentDbAdapter { agentdb }
    }

    /// The underlying memory (the consolidation engine reads it).
    pub fn get_agentdb_memory(&self) -> M {
        self.agentdb.clone()
    }

    pub fn get_user_profile_store(&self) -> Option<Rc<UserProfileStore>> {
        self.agentdb.get_user_profile_store()
    }

    pub fn get_task_execution_store(&self) -> Option<Rc<TaskExecutionStore>> {
        self.agentdb.get_task_execution_store()
    }

    /// `getStats()` with the members a unified store adds to the manager's.
    pub fn get_unified_stats(&self) -> Result<UnifiedMemoryStats, AppError> {
        self.agentdb.get_stats()
    }
}

#[async_trait::async_trait(?Send)]
impl<M: AdaptedMemory> IMemoryManager for AgentDbAdapter<M> {
    async fn initialize(&self) -> Result<MemoryResult<()>, AppError> {
        // The method returns the store's promise: two more ticks.
        let done = start(self.agentdb.initialize());
        yield_now().await;
        Ok(done.await)
    }

    async fn shutdown(&self) -> Result<MemoryResult<()>, AppError> {
        let done = start(self.agentdb.shutdown());
        yield_now().await;
        Ok(done.await)
    }

    async fn cache_analysis(
        &self,
        analysis: StradaProjectAnalysis,
        project_path: &str,
        _options: Option<CacheAnalysisOptions>,
    ) -> Result<MemoryResult<()>, AppError> {
        let done = start(
            self.agentdb
                .cache_analysis(analysis, project_path.to_owned()),
        );
        yield_now().await;
        Ok(done.await)
    }

    async fn get_cached_analysis(
        &self,
        project_path: &str,
        max_age_ms: Option<f64>,
    ) -> Result<MemoryResult<Option<StradaProjectAnalysis>>, AppError> {
        let found = start(self.agentdb.get_cached_analysis(project_path, max_age_ms)).await;
        Ok(found.map(|analysis| analysis.map(Rc::unwrap_or_clone)))
    }

    async fn store_conversation(
        &self,
        chat_id: &str,
        summary: &JsString,
        options: Option<StoreConversationOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        let stored =
            self.agentdb
                .store_entry(conversation(chat_id, summary, options.unwrap_or_default()));
        Ok(start(stored)
            .await
            .map(|entry| entry.borrow().base.id.clone()))
    }

    async fn retrieve(
        &self,
        options: RetrievalOptions,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        let this = self.clone();
        Ok(this.retrieve_results(options).await)
    }

    async fn retrieve_from_chat(
        &self,
        chat_id: &str,
        options: Option<ChatSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult<ConversationMemoryEntry>>>, AppError> {
        let this = self.clone();
        Ok(this.chat_results(chat_id.to_owned(), options).await)
    }

    fn get_stats(&self) -> Result<MemoryStats, AppError> {
        Ok(self.agentdb.get_stats()?.base)
    }

    fn get_stats_view(&self) -> Result<Object, AppError> {
        Ok(self.agentdb.get_stats()?.to_object())
    }

    fn get_health(&self) -> Result<MemoryHealth, AppError> {
        health::health(&self.agentdb)
    }

    async fn invalidate_analysis(&self, _: &str) -> Result<MemoryResult<()>, AppError> {
        unreachable!("no caller of invalidateAnalysis")
    }

    async fn get_chat_history(
        &self,
        _: &str,
        _: Option<ChatHistoryOptions>,
    ) -> Result<MemoryResult<Vec<ConversationMemoryEntry>>, AppError> {
        unreachable!("no caller of getChatHistory")
    }

    async fn store_note(
        &self,
        _: &JsString,
        _: Option<StoreNoteOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unreachable!("no caller of storeNote")
    }

    async fn store_error(
        &self,
        _: &AppError,
        _: StoreErrorContext,
        _: Option<StoreErrorOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unreachable!("no caller of storeError")
    }

    async fn resolve_error(&self, _: &str, _: &JsString) -> Result<MemoryResult<()>, AppError> {
        unreachable!("no caller of resolveError")
    }

    async fn store_entry(&self, _: NewMemoryEntry) -> Result<MemoryResult<MemoryEntry>, AppError> {
        unreachable!("no caller of storeEntry")
    }

    async fn get_entry(&self, _: &str) -> Result<MemoryResult<Option<MemoryEntry>>, AppError> {
        unreachable!("no caller of getEntry")
    }

    async fn update_entry(
        &self,
        _: &str,
        _: Object,
    ) -> Result<MemoryResult<MemoryEntry>, AppError> {
        unreachable!("no caller of updateEntry")
    }

    async fn delete_entry(&self, _: &str) -> Result<MemoryResult<bool>, AppError> {
        unreachable!("no caller of deleteEntry")
    }

    async fn retrieve_paginated(
        &self,
        _: RetrievalOptions,
        _: Pagination,
    ) -> Result<MemoryResult<PaginatedRetrievalResult>, AppError> {
        unreachable!("no caller of retrievePaginated")
    }

    async fn retrieve_semantic(
        &self,
        _: &JsString,
        _: Option<SemanticSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        unreachable!("no caller of retrieveSemantic")
    }

    async fn archive_old_entries(&self, _: f64) -> Result<MemoryResult<f64>, AppError> {
        unreachable!("no caller of archiveOldEntries")
    }

    async fn compact(&self) -> Result<MemoryResult<Compaction>, AppError> {
        unreachable!("no caller of compact")
    }

    async fn export(&self, _: Option<ExportOptions>) -> Result<MemoryResult<Object>, AppError> {
        unreachable!("no caller of export")
    }

    async fn import(&self, _: Object) -> Result<MemoryResult<f64>, AppError> {
        unreachable!("no caller of import")
    }
}

/// The entry `storeConversation` hands to the store.
fn conversation(
    chat_id: &str,
    summary: &JsString,
    options: StoreConversationOptions,
) -> NewUnifiedEntry {
    let mut tags = options.tags.unwrap_or_default();
    tags.push("conversation".into());
    let importance = options.importance.unwrap_or(MemoryImportance::Medium);
    let importance_score = importance_to_score(&importance).unwrap_or(f64::NAN);
    let mut metadata = Object::new();
    if let Some(message) = options.user_message.filter(|m| !m.is_empty()) {
        metadata.insert("userMessage", Value::String(message));
    }
    if let Some(message) = options.assistant_message.filter(|m| !m.is_empty()) {
        metadata.insert("assistantMessage", Value::String(message));
    }
    if let Some(turn) = options.turn_number {
        metadata.insert("turnNumber", Value::Number(turn));
    }
    NewUnifiedEntry {
        entry: NewMemoryEntry {
            content: summary.clone(),
            last_accessed_at: None,
            tags,
            importance,
            archived: false,
            embedding: None,
            metadata,
            chat_id: Some(chat_id.to_owned()),
            user_id: options.user_id.filter(|id| !id.is_empty()),
            project_id: None,
            shared: None,
            body: MemoryEntryBody::Other(Some("conversation".to_owned())),
            read_from: Object::new(),
        },
        state: UnifiedState {
            embedding_provenance: None,
            domain: None,
            tier: MemoryTier::Working,
            expires_at: None,
            importance_score,
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: None,
            version: None,
        },
        created_at: None,
    }
}
