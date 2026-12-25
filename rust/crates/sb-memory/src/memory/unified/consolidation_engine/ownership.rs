//! Whose memory a row is, and whose a summary of several rows is.

use std::collections::HashSet;

use sb_contracts::memory::unified::unified_memory_interface::{
    HISTOGRAM_PROVENANCE, TFIDF_PROVENANCE, UNKNOWN_PROVENANCE, UnifiedMemoryEntry,
};
use sb_js::JsString;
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
    /// Members the fields do not hold; see [`FilterableEntry::kept`].
    pub kept: Object,
}

/// The ownership-bearing fields of a row, however they were written.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OwnedRow {
    pub chat_id: Option<String>,
    pub user_id: Option<String>,
    pub project_id: Option<String>,
    pub shared: Option<bool>,
    pub metadata: Object,
    /// Stored members the fields do not hold; see [`FilterableEntry::kept`].
    pub kept: Object,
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
            kept: base.read_from.clone(),
        }
    }
}

/// The owner a row names, as the row holds it.
struct Owner {
    chat: Value,
    user: Option<JsString>,
    project: Option<JsString>,
    shared: bool,
}

fn owner_of(row: &OwnedRow) -> Owner {
    let chat = match (row.kept.get("chatId"), row.chat_id.as_deref()) {
        (Some(raw), _) => raw.clone(),
        (None, None | Some("")) => Value::from(UNSCOPED_CHAT_ID),
        (None, Some(chat)) => Value::from(chat),
    };
    let shared = is_explicitly_shared(&FilterableEntry {
        shared: row.shared,
        metadata: row.metadata.clone(),
        ..FilterableEntry::default()
    });
    let identity = |direct: Option<&str>, key| identity(direct, &row.kept, &row.metadata, key);
    Owner {
        chat,
        user: identity(row.user_id.as_deref(), "userId"),
        project: identity(row.project_id.as_deref(), "projectId"),
        shared,
    }
}

impl From<Owner> for SummaryOwnership {
    fn from(owner: Owner) -> Self {
        let text = |value: &JsString| String::from_utf16(value.units()).ok();
        let mut kept = Object::new();
        let chat_id = owner.chat.as_str().and_then(text);
        if chat_id.is_none() {
            kept.insert("chatId", owner.chat.clone());
        }
        for (name, value) in [("userId", &owner.user), ("projectId", &owner.project)] {
            if let Some(value) = value
                && text(value).is_none()
            {
                kept.insert(name, Value::String(value.clone()));
            }
        }
        let lossy = |value: Option<JsString>| value.map(|v| v.to_string_lossy());
        SummaryOwnership {
            chat_id: chat_id.unwrap_or_else(|| UNSCOPED_CHAT_ID.to_owned()),
            user_id: lossy(owner.user),
            project_id: lossy(owner.project),
            shared: owner.shared,
            kept,
        }
    }
}

/// Normalized ownership of one row.
pub fn entry_ownership(row: &OwnedRow) -> SummaryOwnership {
    owner_of(row).into()
}

/// Partition key: rows that differ in it are never merged. A share crosses chats only.
pub fn ownership_key(row: &OwnedRow) -> String {
    let owner = owner_of(row);
    let key = Value::Array(vec![
        Value::String(owner.user.unwrap_or_default()),
        Value::String(owner.project.unwrap_or_default()),
        Value::Bool(owner.shared),
        if owner.shared {
            Value::from("")
        } else {
            owner.chat
        },
    ]);
    // Texts, a boolean and what a row held as JSON: nothing `stringify` refuses.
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
pub(super) fn has_semantic_vector(provenance: Option<&Value>) -> bool {
    let others = [HISTOGRAM_PROVENANCE, UNKNOWN_PROVENANCE, TFIDF_PROVENANCE];
    provenance.is_some_and(|p| !others.iter().any(|other| *p == Value::from(*other)))
}
