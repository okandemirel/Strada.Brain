//! Queries.

use sb_js::JsString;

use super::MemoryTier;
use crate::memory::entry::{MemoryEntryType, MemoryScope};
use crate::memory::query::BaseRetrievalOptions;
use crate::str_union::str_union;

str_union!(SearchMode {
    Exact = "exact",
    Semantic = "semantic",
    Hybrid = "hybrid",
    Fulltext = "fulltext",
});

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnifiedMemoryQuery {
    pub base: BaseRetrievalOptions,
    pub semantic: Option<bool>,
    pub embedding: Option<Vec<f64>>,
    pub tier: Option<MemoryTier>,
    pub domain: Option<String>,
    pub min_importance: Option<f64>,
    pub include_expired: Option<bool>,
    pub use_mmr: Option<bool>,
    pub mmr_lambda: Option<f64>,
    pub r#type: Option<MemoryEntryType>,
    pub mode: Option<SearchMode>,
    pub query: Option<JsString>,
    pub chat_id: Option<String>,
}

/// The options of `retrieveHybrid`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HybridOptions {
    pub semantic_weight: Option<f64>,
    pub tier: Option<MemoryTier>,
    pub limit: Option<f64>,
    pub use_mmr: Option<bool>,
    pub scope: Option<MemoryScope>,
}
