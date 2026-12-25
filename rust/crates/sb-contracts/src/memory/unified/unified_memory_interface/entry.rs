//! Tiers and the unified entry.

use super::EmbeddingProvenance;
use crate::memory::entry::{
    AnalysisFields, CommandFields, ConversationFields, ErrorFields, MemoryEntry, MemoryEntryBase,
    MemoryEntryBody, NewMemoryEntry, NoteFields, ProjectFields, TaskFields,
};
use crate::open_union::open_union;

open_union!(MemoryTier {
    /// Active context, current session.
    Working = "working",
    /// The last N conversations.
    Ephemeral = "ephemeral",
    /// Long-term knowledge.
    Persistent = "persistent",
});

#[derive(Clone, Debug, PartialEq)]
pub struct TierConfig {
    pub max_entries: f64,
    pub default_ttl: f64,
    pub use_hnsw: bool,
    /// 0 to 9.
    pub compression_level: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TierStats {
    pub tier: MemoryTier,
    pub entry_count: f64,
    pub max_entries: f64,
    pub oldest_entry_at: Option<f64>,
    pub newest_entry_at: Option<f64>,
    pub average_importance: f64,
}

/// What a unified entry has beyond [`MemoryEntryBase`], which holds its vector.
#[derive(Clone, Debug, PartialEq)]
pub struct UnifiedState {
    /// Absent only on legacy rows.
    pub embedding_provenance: Option<EmbeddingProvenance>,
    pub domain: Option<String>,
    pub tier: MemoryTier,
    pub expires_at: Option<f64>,
    pub importance_score: f64,
    pub decayed_at: Option<f64>,
    /// Only ever `true` in the source.
    pub persistent_origin: Option<bool>,
    pub hnsw_index: Option<f64>,
    /// An analysis entry has none.
    pub version: Option<f64>,
}

/// A unified entry. Its base has a `chat_id` and a `last_accessed_at`, and no `unified`. The
/// `embedding` is `None` for a stored row without a vector that could not be embedded again.
#[derive(Clone, Debug, PartialEq)]
pub struct UnifiedEntry<B> {
    pub base: MemoryEntryBase,
    pub state: UnifiedState,
    pub body: B,
}

pub type UnifiedConversationMemoryEntry = UnifiedEntry<ConversationFields>;
pub type UnifiedAnalysisMemoryEntry = UnifiedEntry<AnalysisFields>;
pub type UnifiedNoteMemoryEntry = UnifiedEntry<NoteFields>;
pub type UnifiedErrorMemoryEntry = UnifiedEntry<ErrorFields>;
pub type UnifiedCommandMemoryEntry = UnifiedEntry<CommandFields>;
pub type UnifiedTaskMemoryEntry = UnifiedEntry<TaskFields>;
pub type UnifiedProjectMemoryEntry = UnifiedEntry<ProjectFields>;
pub type UnifiedMemoryEntry = UnifiedEntry<MemoryEntryBody>;

impl<B: Into<MemoryEntryBody>> UnifiedEntry<B> {
    /// The same object seen as a `MemoryEntry`: it keeps what the store added.
    pub fn into_memory_entry(self) -> MemoryEntry {
        let mut base = self.base;
        base.unified = Some(Box::new(self.state));
        MemoryEntry {
            base,
            body: self.body.into(),
        }
    }
}

/// An entry to store: all of a unified one but `id`, `accessCount`, `lastAccessedAt` and
/// `version`; `created_at` is for imports that carry the original time. Without an `embedding`
/// the store makes one.
#[derive(Clone, Debug, PartialEq)]
pub struct NewUnifiedEntry {
    /// Its `last_accessed_at` is not read.
    pub entry: NewMemoryEntry,
    /// Its `version` is not read.
    pub state: UnifiedState,
    pub created_at: Option<f64>,
}

/// `Partial<TierConfig>`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PartialTierConfig {
    pub max_entries: Option<f64>,
    pub default_ttl: Option<f64>,
    pub use_hnsw: Option<bool>,
    pub compression_level: Option<f64>,
}
