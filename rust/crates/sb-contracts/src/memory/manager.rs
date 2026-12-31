//! Statistics, decay and the manager interface of `memory/memory.interface.ts`.
//!
//! A method that returns `Promise<Result<T, Error>>` can reject (the outer `Err`) or resolve to
//! an error result (the inner one).

use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::entry::{
    ConversationMemoryEntry, MemoryEntry, MemoryEntryType, MemoryImportance, MemoryMetadata,
    MemoryOwnershipOptions, NewMemoryEntry,
};
use super::query::{
    ChatSearchOptions, PaginatedRetrievalResult, RetrievalOptions, RetrievalResult,
    SemanticSearchOptions,
};
use crate::AppError;
use crate::intelligence::strada_analyzer::StradaProjectAnalysis;
use crate::str_union::str_union;

/// `Result<T, Error>`.
pub type MemoryResult<T> = Result<T, AppError>;

#[derive(Clone, Debug, PartialEq)]
pub struct MemoryStats {
    pub total_entries: f64,
    /// Type to count, in the order the store sets them.
    pub entries_by_type: Object,
    /// Importance to count.
    pub entries_by_importance: Object,
    pub conversation_count: f64,
    pub note_count: f64,
    pub error_count: f64,
    pub archived_count: f64,
    pub has_analysis_cache: bool,
    pub storage_size_bytes: f64,
    pub last_compacted_at: Option<f64>,
    pub average_query_time_ms: f64,
}

impl MemoryStats {
    /// The object as JSON shows it, members in the order the stores set them.
    pub fn to_object(&self) -> Object {
        let mut out = Object::new();
        out.insert("totalEntries", self.total_entries);
        out.insert("entriesByType", Value::Object(self.entries_by_type.clone()));
        out.insert(
            "entriesByImportance",
            Value::Object(self.entries_by_importance.clone()),
        );
        out.insert("conversationCount", self.conversation_count);
        out.insert("noteCount", self.note_count);
        out.insert("errorCount", self.error_count);
        out.insert("archivedCount", self.archived_count);
        out.insert("hasAnalysisCache", self.has_analysis_cache);
        out.insert("storageSizeBytes", self.storage_size_bytes);
        if let Some(at) = self.last_compacted_at {
            out.insert("lastCompactedAt", at);
        }
        out.insert("averageQueryTimeMs", self.average_query_time_ms);
        out
    }
}

str_union!(IndexHealth {
    Healthy = "healthy",
    Degraded = "degraded",
    Critical = "critical",
});

#[derive(Clone, Debug, PartialEq)]
pub struct MemoryHealth {
    pub healthy: bool,
    pub issues: Vec<JsString>,
    pub storage_usage_percent: f64,
    pub index_health: IndexHealth,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecayTierStats {
    pub entries: f64,
    pub avg_score: f64,
    pub at_floor: f64,
    pub lambda: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecayStats {
    pub enabled: bool,
    /// Tier name to its statistics, in insertion order.
    pub tiers: Vec<(String, DecayTierStats)>,
    pub exempt_domains: Vec<String>,
    pub total_exempt: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecayLambdas {
    pub working: f64,
    pub ephemeral: f64,
    pub persistent: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MemoryDecayConfig {
    pub enabled: bool,
    pub lambdas: DecayLambdas,
    pub exempt_domains: Vec<String>,
    pub timeout_ms: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CacheAnalysisOptions {
    pub ttl: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoreConversationOptions {
    pub tags: Option<Vec<JsString>>,
    pub importance: Option<MemoryImportance>,
    pub turn_number: Option<f64>,
    pub user_message: Option<JsString>,
    pub assistant_message: Option<JsString>,
    /// Set, that person recalls it from any of their chats; absent, its chat only.
    pub user_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatHistoryOptions {
    pub limit: Option<f64>,
    pub before: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoreNoteOptions {
    pub ownership: MemoryOwnershipOptions,
    pub title: Option<JsString>,
    pub tags: Option<Vec<JsString>>,
    pub importance: Option<MemoryImportance>,
    pub source: Option<JsString>,
    pub metadata: Option<MemoryMetadata>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoreErrorContext {
    pub category: JsString,
    pub location: Option<JsString>,
    pub chat_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoreErrorOptions {
    pub tags: Option<Vec<JsString>>,
    pub metadata: Option<MemoryMetadata>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pagination {
    pub page: f64,
    pub page_size: f64,
    pub cursor: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExportOptions {
    pub types: Option<Vec<MemoryEntryType>>,
    pub after: Option<f64>,
    pub before: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Compaction {
    pub freed_bytes: f64,
}

/// Persistent project knowledge and conversation memory.
#[async_trait::async_trait(?Send)]
pub trait IMemoryManager {
    async fn initialize(&self) -> Result<MemoryResult<()>, AppError>;

    async fn shutdown(&self) -> Result<MemoryResult<()>, AppError>;

    async fn cache_analysis(
        &self,
        analysis: StradaProjectAnalysis,
        project_path: &str,
        options: Option<CacheAnalysisOptions>,
    ) -> Result<MemoryResult<()>, AppError>;

    async fn get_cached_analysis(
        &self,
        project_path: &str,
        max_age_ms: Option<f64>,
    ) -> Result<MemoryResult<Option<StradaProjectAnalysis>>, AppError>;

    async fn invalidate_analysis(&self, project_path: &str) -> Result<MemoryResult<()>, AppError>;

    async fn store_conversation(
        &self,
        chat_id: &str,
        summary: &JsString,
        options: Option<StoreConversationOptions>,
    ) -> Result<MemoryResult<String>, AppError>;

    async fn get_chat_history(
        &self,
        chat_id: &str,
        options: Option<ChatHistoryOptions>,
    ) -> Result<MemoryResult<Vec<ConversationMemoryEntry>>, AppError>;

    async fn store_note(
        &self,
        content: &JsString,
        options: Option<StoreNoteOptions>,
    ) -> Result<MemoryResult<String>, AppError>;

    async fn store_error(
        &self,
        error: &AppError,
        context: StoreErrorContext,
        options: Option<StoreErrorOptions>,
    ) -> Result<MemoryResult<String>, AppError>;

    async fn resolve_error(
        &self,
        id: &str,
        resolution: &JsString,
    ) -> Result<MemoryResult<()>, AppError>;

    async fn store_entry(
        &self,
        entry: NewMemoryEntry,
    ) -> Result<MemoryResult<MemoryEntry>, AppError>;

    async fn get_entry(&self, id: &str) -> Result<MemoryResult<Option<MemoryEntry>>, AppError>;

    /// `updates` is spread over the entry: its members, under the source's names.
    async fn update_entry(
        &self,
        id: &str,
        updates: Object,
    ) -> Result<MemoryResult<MemoryEntry>, AppError>;

    async fn delete_entry(&self, id: &str) -> Result<MemoryResult<bool>, AppError>;

    async fn retrieve(
        &self,
        options: RetrievalOptions,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError>;

    async fn retrieve_paginated(
        &self,
        options: RetrievalOptions,
        pagination: Pagination,
    ) -> Result<MemoryResult<PaginatedRetrievalResult>, AppError>;

    async fn retrieve_semantic(
        &self,
        query: &JsString,
        options: Option<SemanticSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult>>, AppError>;

    async fn retrieve_from_chat(
        &self,
        chat_id: &str,
        options: Option<ChatSearchOptions>,
    ) -> Result<MemoryResult<Vec<RetrievalResult<ConversationMemoryEntry>>>, AppError>;

    async fn archive_old_entries(&self, before: f64) -> Result<MemoryResult<f64>, AppError>;

    async fn compact(&self) -> Result<MemoryResult<Compaction>, AppError>;

    fn get_stats(&self) -> Result<MemoryStats, AppError>;

    /// The whole object `getStats()` answers, for the views that send it on as it is. A store
    /// that answers more than [`MemoryStats`] shows the rest here.
    fn get_stats_view(&self) -> Result<Object, AppError> {
        Ok(self.get_stats()?.to_object())
    }

    fn get_health(&self) -> Result<MemoryHealth, AppError>;

    /// `getDecayStats?()`: `None` when the manager has none.
    fn get_decay_stats(&self) -> Option<Result<DecayStats, AppError>> {
        None
    }

    async fn export(
        &self,
        options: Option<ExportOptions>,
    ) -> Result<MemoryResult<Object>, AppError>;

    async fn import(&self, data: Object) -> Result<MemoryResult<f64>, AppError>;
}

/// The numeric value of a level, for comparison; `None` (`undefined`) for a text that is none.
pub fn get_importance_value(importance: &MemoryImportance) -> Option<f64> {
    match importance {
        MemoryImportance::Low => Some(1.0),
        MemoryImportance::Medium => Some(2.0),
        MemoryImportance::High => Some(3.0),
        MemoryImportance::Critical => Some(4.0),
        MemoryImportance::Other(_) => None,
    }
}
