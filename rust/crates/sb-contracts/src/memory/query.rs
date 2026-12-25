//! Retrieval options and results of `memory/memory.interface.ts`.

use sb_js::JsString;

use super::entry::{MemoryEntry, MemoryEntryType, MemoryImportance, MemoryScope};
use crate::str_union::str_union;

str_union!(SortOrder {
    Relevance = "relevance",
    Newest = "newest",
    Oldest = "oldest",
    MostAccessed = "most_accessed",
});

/// The members every retrieval has.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BaseRetrievalOptions {
    pub limit: Option<f64>,
    pub min_score: Option<f64>,
    pub sort_by: Option<SortOrder>,
    /// All must match.
    pub tags: Option<Vec<JsString>>,
    /// Filters in any mode; `type` mode always has it.
    pub types: Option<Vec<MemoryEntryType>>,
    pub importance: Option<Vec<MemoryImportance>>,
    pub include_archived: Option<bool>,
    pub after: Option<f64>,
    pub before: Option<f64>,
    pub include_embeddings: Option<bool>,
    /// A caller passing none is unscoped.
    pub scope: Option<MemoryScope>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Retrieval<M> {
    pub base: BaseRetrievalOptions,
    pub mode: M,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextMode {
    pub query: JsString,
    pub use_tf_idf: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SemanticMode {
    pub query: JsString,
    pub embedding: Option<Vec<f64>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HybridMode {
    pub query: JsString,
    pub semantic_weight: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatMode {
    pub chat_id: String,
    pub query: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeMode {
    pub query: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RetrievalMode {
    Text(TextMode),
    Semantic(SemanticMode),
    Hybrid(HybridMode),
    Chat(ChatMode),
    Type(TypeMode),
}

impl RetrievalMode {
    /// The `mode` member.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Text(_) => "text",
            Self::Semantic(_) => "semantic",
            Self::Hybrid(_) => "hybrid",
            Self::Chat(_) => "chat",
            Self::Type(_) => "type",
        }
    }
}

pub type TextRetrievalOptions = Retrieval<TextMode>;
pub type SemanticRetrievalOptions = Retrieval<SemanticMode>;
pub type HybridRetrievalOptions = Retrieval<HybridMode>;
pub type ChatRetrievalOptions = Retrieval<ChatMode>;
pub type TypeRetrievalOptions = Retrieval<TypeMode>;
pub type RetrievalOptions = Retrieval<RetrievalMode>;

/// `Omit<SemanticRetrievalOptions, "mode" | "query">`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SemanticSearchOptions {
    pub base: BaseRetrievalOptions,
    pub embedding: Option<Vec<f64>>,
}

/// `Omit<ChatRetrievalOptions, "mode" | "chatId">`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatSearchOptions {
    pub base: BaseRetrievalOptions,
    pub query: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RetrievalResult<T = MemoryEntry> {
    pub entry: T,
    pub score: f64,
    pub match_reason: Option<JsString>,
    pub matched_terms: Option<Vec<JsString>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaginatedRetrievalResult<T = MemoryEntry> {
    pub results: Vec<RetrievalResult<T>>,
    pub total_count: f64,
    pub page: f64,
    pub page_size: f64,
    pub has_more: bool,
    pub next_cursor: Option<String>,
}
