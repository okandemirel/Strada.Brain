//! Whose memory a row is, and whose a summary of several rows is.

use std::collections::HashSet;

use sb_contracts::memory::unified::unified_memory_interface::{
    HISTOGRAM_PROVENANCE, TFIDF_PROVENANCE, UNKNOWN_PROVENANCE, UnifiedMemoryEntry,
};
use sb_js::json::{self, Object, Value};

use crate::memory::retrieval_filters::{
    FilterableEntry, UNSCOPED_CHAT_ID, identity, is_explicitly_shared,
};

/// The ownership a consolidation summary can carry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SummaryOwnership {
    pub chat_id: String,
    pub user_id: Option<String>,
    pub project_id: Option<String>,
    pub shared: bool,
}

/// The ownership-bearing fields of a row, however they were written.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OwnedRow {
    pub chat_id: Option<String>,
    pub user_id: Option<String>,
    pub project_id: Option<String>,
    pub shared: Option<bool>,
    pub metadata: Object,
}

impl From<&UnifiedMemoryEntry> for OwnedRow {
    fn from(entry: &UnifiedMemoryEntry) -> Self {
        let base = &entry.base;
        OwnedRow {
            chat_id: base.chat_id.clone(),
            user_id: base.user_id.clone(),
            project_id: base.project_id.clone(),
            shared: base.shared,
            metadata: base.metadata.clone(),
        }
    }
}

/// Normalized ownership of one row.
pub fn entry_ownership(row: &OwnedRow) -> SummaryOwnership {
    let chat_id = match row.chat_id.as_deref() {
        None | Some("") => UNSCOPED_CHAT_ID.to_owned(),
        Some(chat) => chat.to_owned(),
    };
    let shared = is_explicitly_shared(&FilterableEntry {
        shared: row.shared,
        metadata: row.metadata.clone(),
        ..FilterableEntry::default()
    });
    SummaryOwnership {
        chat_id,
        user_id: identity(row.user_id.as_deref(), &row.metadata, "userId"),
        project_id: identity(row.project_id.as_deref(), &row.metadata, "projectId"),
        shared,
    }
}

/// Partition key: rows that differ in it are never merged. A share crosses chats only.
pub fn ownership_key(row: &OwnedRow) -> String {
    let owner = entry_ownership(row);
    let text = |s: &str| Value::from(s);
    let key = Value::Array(vec![
        text(owner.user_id.as_deref().unwrap_or("")),
        text(owner.project_id.as_deref().unwrap_or("")),
        Value::Bool(owner.shared),
        text(if owner.shared { "" } else { &owner.chat_id }),
    ]);
    // Strings and a boolean: nothing `stringify` refuses.
    json::stringify(&key).unwrap_or_default()
}

/// Ownership of a summary of `members`: their one owner; for a mixed list the first member's,
/// shared only when every member is.
pub fn summary_ownership(members: &[OwnedRow]) -> SummaryOwnership {
    let Some(first_row) = members.first() else {
        return SummaryOwnership {
            chat_id: UNSCOPED_CHAT_ID.to_owned(),
            ..SummaryOwnership::default()
        };
    };
    let mut first = entry_ownership(first_row);
    let keys: HashSet<String> = members.iter().map(ownership_key).collect();
    if keys.len() == 1 {
        return first;
    }
    first.shared = members.iter().all(|m| entry_ownership(m).shared);
    first
}

/// True when the vector came from a semantic embedder, so that its cosine says something
/// about meaning.
pub(super) fn has_semantic_vector(provenance: Option<&str>) -> bool {
    provenance.is_some_and(|p| {
        p != HISTOGRAM_PROVENANCE && p != UNKNOWN_PROVENANCE && p != TFIDF_PROVENANCE
    })
}
