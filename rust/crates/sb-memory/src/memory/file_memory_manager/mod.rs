//! `memory/file-memory-manager.ts`: the memory kept in two JSON files, ranked by TF-IDF. It
//! serves when the AgentDB memory cannot start.
//!
//! ```text
//! <dbPath>/
//!   memory.json    entries and the TF-IDF index
//!   analysis.json  the cached project analysis
//! ```
//!
//! An entry is held as the object the original holds: its files may give any member any value.
//! The members of [`IMemoryManager`] that nothing calls are not ported; they panic (see the
//! port record). `OptimizedTextIndex` is [`TextIndex`], whose vectors for this store are
//! [`TextIndex::compute_tfidf_by_length`].

mod analysis_cache;
mod entry;
mod eviction;
mod flush;
mod retrieval;
mod stats;
mod store;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::memory_interface::{
    CacheAnalysisOptions, ChatHistoryOptions, ChatSearchOptions, Compaction,
    ConversationMemoryEntry, ExportOptions, IMemoryManager, MemoryEntry, MemoryHealth,
    MemoryResult, MemoryStats, NewMemoryEntry, PaginatedRetrievalResult, Pagination,
    RetrievalOptions, RetrievalResult, SemanticSearchOptions, StoreConversationOptions,
    StoreErrorContext, StoreErrorOptions, StoreNoteOptions,
};
use sb_js::JsString;
use sb_js::json::Object;
use sb_rt::common::lru_cache::LruCache;
use sb_rt::{Task, TimerHandle};

use self::analysis_cache::CachedAnalysis;
use self::retrieval::Caches;
use super::text_index::TextIndex;

const DEFAULT_MAX_ENTRIES: f64 = 500.0;

/// The analysis as `analysis.json` holds it, for the replay of recorded worlds.
#[cfg(any(test, feature = "test-hooks"))]
pub fn analysis_to_json(analysis: &StradaProjectAnalysis) -> sb_js::json::Value {
    crate::memory::unified::agentdb_memory::analysis_json::analysis_value(analysis)
}

/// The reverse of [`analysis_to_json`].
#[cfg(any(test, feature = "test-hooks"))]
pub fn analysis_from_json(value: &sb_js::json::Value) -> StradaProjectAnalysis {
    crate::memory::unified::agentdb_memory::analysis_json::analysis_from_value(value)
}

struct Inner {
    db_path: String,
    max_entries: f64,
    entries: RefCell<Vec<Object>>,
    index: RefCell<TextIndex>,
    caches: RefCell<Caches>,
    cached_analysis: RefCell<Option<CachedAnalysis>>,
    /// The debounced flush.
    flush_timer: RefCell<Option<TimerHandle>>,
    /// The flush that comes however many changes follow.
    deadline_timer: RefCell<Option<TimerHandle>>,
    dirty: Cell<bool>,
    pending_flush: Cell<bool>,
    /// Flushes run one at a time: the timers and `shutdown` can both start one.
    flush_chain: RefCell<Task<()>>,
    /// `memory.json` exists but could neither be read nor moved aside. Saving would replace
    /// data this process never loaded, so it is refused.
    persistence_blocked: Cell<bool>,
    /// When each entry was last used.
    access: RefCell<LruCache<String, f64>>,
}

/// `FileMemoryManager`. A clone is the same manager.
#[derive(Clone)]
pub struct FileMemoryManager(Rc<Inner>);

impl FileMemoryManager {
    /// `max_entries` is 500 when absent.
    pub fn new(db_path: &str, max_entries: Option<f64>) -> Self {
        let chain = Task::pending();
        chain.settle(());
        FileMemoryManager(Rc::new(Inner {
            db_path: db_path.to_owned(),
            max_entries: max_entries.unwrap_or(DEFAULT_MAX_ENTRIES),
            entries: RefCell::new(Vec::new()),
            index: RefCell::new(TextIndex::new()),
            caches: RefCell::new(Caches::default()),
            cached_analysis: RefCell::new(None),
            flush_timer: RefCell::new(None),
            deadline_timer: RefCell::new(None),
            dirty: Cell::new(false),
            pending_flush: Cell::new(false),
            flush_chain: RefCell::new(chain),
            persistence_blocked: Cell::new(false),
            access: RefCell::new(LruCache::new(100.0)),
        }))
    }
}

#[async_trait::async_trait(?Send)]
impl IMemoryManager for FileMemoryManager {
    async fn initialize(&self) -> Result<MemoryResult<()>, AppError> {
        Ok(self.start_up().await)
    }

    async fn shutdown(&self) -> Result<MemoryResult<()>, AppError> {
        Ok(self.close().await)
    }

    async fn cache_analysis(
        &self,
        analysis: StradaProjectAnalysis,
        project_path: &str,
        _options: Option<CacheAnalysisOptions>,
    ) -> Result<MemoryResult<()>, AppError> {
        Ok(self.keep_analysis(analysis, project_path).await)
    }

    async fn get_cached_analysis(
        &self,
        project_path: &str,
        max_age_ms: Option<f64>,
    ) -> Result<MemoryResult<Option<StradaProjectAnalysis>>, AppError> {
        Ok(Ok(self.cached(project_path, max_age_ms)))
    }

    async fn store_conversation(
        &self,
        chat_id: &str,
        summary: &JsString,
        options: Option<StoreConversationOptions>,
    ) -> Result<MemoryResult<String>, AppError> {
        Ok(self.add_conversation(chat_id, summary, options.unwrap_or_default()))
    }

    async fn retrieve(
        &self,
        options: RetrievalOptions,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError> {
        Ok(self.search(&options))
    }

    fn get_stats(&self) -> Result<MemoryStats, AppError> {
        self.stats()
    }

    fn get_health(&self) -> Result<MemoryHealth, AppError> {
        Ok(self.health())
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

    async fn retrieve_from_chat(
        &self,
        _: &str,
        _: Option<ChatSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult<ConversationMemoryEntry>>>, AppError> {
        unreachable!("no caller of retrieveFromChat")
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
