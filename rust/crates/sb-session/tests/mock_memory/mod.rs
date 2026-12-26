//! A memory manager that only retrieves and stores conversations; the rest is never called.

#![allow(dead_code, clippy::unimplemented)]

use std::cell::RefCell;

use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::entry::*;
use sb_contracts::memory::manager::*;
use sb_contracts::memory::query::*;
use sb_js::JsString;
use sb_js::json::Object;

pub type Found = Result<MemoryResult<Vec<RetrievalResult>>, AppError>;
type Retrieve = Box<dyn Fn(&RetrievalOptions) -> LocalFuture<'static, Found>>;

type Stored = Result<MemoryResult<String>, AppError>;
type Store = Box<dyn Fn(&str, &JsString, &StoreConversationOptions) -> Stored>;

#[derive(Default)]
pub struct Memory {
    /// `storeConversation`; absent, it stores.
    pub store: Option<Store>,
    /// `retrieve`; absent, the test does not expect the call.
    pub answer: Option<Retrieve>,
    /// The options of each `retrieve`.
    pub asked: RefCell<Vec<RetrievalOptions>>,
    /// The arguments of each `storeConversation`.
    pub stored: RefCell<Vec<(String, JsString, Option<StoreConversationOptions>)>>,
}

#[async_trait::async_trait(?Send)]
impl IMemoryManager for Memory {
    async fn retrieve(&self, options: RetrievalOptions) -> Found {
        self.asked.borrow_mut().push(options.clone());
        (self.answer.as_ref().expect("an unexpected retrieve"))(&options).await
    }

    async fn store_conversation(
        &self,
        chat_id: &str,
        summary: &JsString,
        options: Option<StoreConversationOptions>,
    ) -> Stored {
        if let Some(store) = &self.store {
            return store(chat_id, summary, &options.unwrap_or_default());
        }
        self.stored
            .borrow_mut()
            .push((chat_id.to_owned(), summary.clone(), options));
        Ok(MemoryResult::Ok(String::new()))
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
        unimplemented!()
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
