//! A copy of `tests/memory`, whose cached analysis can be set.

#![allow(dead_code, clippy::unimplemented)]

use std::cell::{Cell, RefCell};

use sb_contracts::AppError;
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::entry::*;
use sb_contracts::memory::manager::*;
use sb_contracts::memory::query::*;
use sb_js::JsString;
use sb_js::json::Object;

type Found = Result<MemoryResult<Vec<RetrievalResult>>, AppError>;

fn found(content: &str) -> RetrievalResult {
    RetrievalResult {
        entry: MemoryEntry {
            base: MemoryEntryBase {
                id: format!("m-{content}"),
                content: JsString::from(content),
                created_at: 0.0,
                last_accessed_at: None,
                access_count: 0.0,
                tags: Vec::new(),
                importance: MemoryImportance::Medium,
                archived: false,
                embedding: None,
                metadata: Object::new(),
                chat_id: None,
                user_id: None,
                project_id: None,
                shared: None,
                unified: None,
                read_from: Object::new(),
            },
            body: MemoryEntryBody::Note(NoteFields {
                kind: NoteKind::Note,
                title: None,
                source: JsString::from(""),
            }),
        },
        score: 0.9,
        match_reason: None,
        matched_terms: None,
    }
}

#[derive(Default)]
pub struct Memory {
    /// What `getCachedAnalysis` answers.
    pub analysis: Option<StradaProjectAnalysis>,
    /// The chat and summary of each `storeConversation`.
    pub stored: RefCell<Vec<(String, JsString)>>,
    /// The `retrieve` calls made.
    pub retrieved: Cell<u32>,
    /// The content every `retrieve` finds, scored 0.9; nothing when unset.
    pub finds: Option<&'static str>,
    /// What every `retrieve` after the first rejects with.
    pub fails_after_first: Option<&'static str>,
}

#[async_trait::async_trait(?Send)]
impl IMemoryManager for Memory {
    async fn retrieve(&self, _: RetrievalOptions) -> Found {
        self.retrieved.set(self.retrieved.get() + 1);
        if self.retrieved.get() > 1
            && let Some(message) = self.fails_after_first
        {
            return Err(AppError::new(message));
        }
        let found = self.finds.map(found).into_iter().collect();
        Ok(MemoryResult::Ok(found))
    }

    async fn store_conversation(
        &self,
        chat_id: &str,
        summary: &JsString,
        _: Option<StoreConversationOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        self.stored
            .borrow_mut()
            .push((chat_id.to_owned(), summary.clone()));
        Ok(MemoryResult::Ok("m".to_owned()))
    }

    fn get_stats(&self) -> Result<MemoryStats, AppError> {
        unimplemented!()
    }

    async fn initialize(&self) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn shutdown(&self) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn cache_analysis(
        &self,
        _: StradaProjectAnalysis,
        _: &str,
        _: Option<CacheAnalysisOptions>,
    ) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn get_cached_analysis(
        &self,
        _: &str,
        _: Option<f64>,
    ) -> Result<MemoryResult<Option<StradaProjectAnalysis>>, AppError> {
        Ok(MemoryResult::Ok(self.analysis.clone()))
    }
    async fn invalidate_analysis(&self, _: &str) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn get_chat_history(
        &self,
        _: &str,
        _: Option<ChatHistoryOptions>,
    ) -> Result<MemoryResult<Vec<ConversationMemoryEntry>>, AppError> {
        unimplemented!()
    }
    async fn store_note(
        &self,
        _: &JsString,
        _: Option<StoreNoteOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unimplemented!()
    }
    async fn store_error(
        &self,
        _: &AppError,
        _: StoreErrorContext,
        _: Option<StoreErrorOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        unimplemented!()
    }
    async fn resolve_error(&self, _: &str, _: &JsString) -> Result<MemoryResult<()>, AppError> {
        unimplemented!()
    }
    async fn store_entry(&self, _: NewMemoryEntry) -> Result<MemoryResult<MemoryEntry>, AppError> {
        unimplemented!()
    }
    async fn get_entry(&self, _: &str) -> Result<MemoryResult<Option<MemoryEntry>>, AppError> {
        unimplemented!()
    }
    async fn update_entry(
        &self,
        _: &str,
        _: Object,
    ) -> Result<MemoryResult<MemoryEntry>, AppError> {
        unimplemented!()
    }
    async fn delete_entry(&self, _: &str) -> Result<MemoryResult<bool>, AppError> {
        unimplemented!()
    }
    async fn retrieve_paginated(
        &self,
        _: RetrievalOptions,
        _: Pagination,
    ) -> Result<MemoryResult<PaginatedRetrievalResult>, AppError> {
        unimplemented!()
    }
    async fn retrieve_semantic(
        &self,
        _: &JsString,
        _: Option<SemanticSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        unimplemented!()
    }
    async fn retrieve_from_chat(
        &self,
        _: &str,
        _: Option<ChatSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult<ConversationMemoryEntry>>>, AppError> {
        unimplemented!()
    }
    async fn archive_old_entries(&self, _: f64) -> Result<MemoryResult<f64>, AppError> {
        unimplemented!()
    }
    async fn compact(&self) -> Result<MemoryResult<Compaction>, AppError> {
        unimplemented!()
    }
    fn get_health(&self) -> Result<MemoryHealth, AppError> {
        unimplemented!()
    }
    async fn export(&self, _: Option<ExportOptions>) -> Result<MemoryResult<Object>, AppError> {
        unimplemented!()
    }
    async fn import(&self, _: Object) -> Result<MemoryResult<f64>, AppError> {
        unimplemented!()
    }
}
