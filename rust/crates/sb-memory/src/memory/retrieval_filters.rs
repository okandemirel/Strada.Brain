//! `memory/retrieval-filters.ts`: the one filter every retrieval path applies.

use sb_contracts::AppError;
use sb_contracts::memory::memory_interface::{
    BaseRetrievalOptions, MemoryEntry, MemoryScope, RetrievalMode, RetrievalOptions,
};
use sb_contracts::memory::unified::unified_memory_interface::{
    UnifiedMemoryEntry, UnifiedMemoryQuery,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};

use crate::memory::unified::agentdb_sqlite::{numeric, truthy};

/// The chatId `storeEntry` assigns when a caller passes none.
pub const UNSCOPED_CHAT_ID: &str = "default";

/// Project-knowledge entry type.
pub const PROJECT_MEMORY_TYPE: &str = "project";

/// The parts of an entry the filters read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilterableEntry {
    /// `None`: the entry has no `type`.
    pub entry_type: Option<String>,
    pub tags: Vec<JsString>,
    pub importance: String,
    pub archived: bool,
    pub created_at: f64,
    pub chat_id: Option<String>,
    pub user_id: Option<String>,
    pub project_id: Option<String>,
    pub shared: Option<bool>,
    pub domain: Option<String>,
    pub tier: Option<String>,
    pub importance_score: Option<f64>,
    pub expires_at: Option<f64>,
    pub metadata: Object,
    /// Stored members the fields above do not hold, under the names they have in the original
    /// (`UnifiedMemoryEntry::base.read_from`). One that is here counts and not its field.
    pub kept: Object,
}

impl FilterableEntry {
    /// `entry[name] === wanted`.
    fn is(&self, name: &str, field: Option<&String>, wanted: &str) -> bool {
        self.kept.get(name).is_none() && field.is_some_and(|value| value == wanted)
    }

    /// `list.includes(entry[name])`.
    fn is_in(&self, name: &str, field: Option<&str>, list: &[String]) -> bool {
        self.kept.get(name).is_none()
            && field.is_some_and(|value| list.iter().any(|item| item == value))
    }

    /// `entry[name]` as a comparison with a number reads it; `None` is `undefined`.
    fn number(&self, name: &str, field: Option<f64>) -> Option<f64> {
        self.kept.get(name).map(numeric).or(field)
    }

    /// `entry.tags.includes(tag)`: a stored text has the tag when it holds it anywhere.
    pub(crate) fn has_tag(&self, tag: &JsString) -> Result<bool, AppError> {
        Ok(match self.kept.get("tags") {
            None => self.tags.contains(tag),
            Some(Value::Array(items)) => items.iter().any(|item| item.as_str() == Some(tag)),
            Some(Value::String(text)) => {
                tag.is_empty() || text.units().windows(tag.len()).any(|w| w == tag.units())
            }
            Some(absent @ (Value::Undefined | Value::Null)) => {
                let what = if *absent == Value::Null {
                    "null"
                } else {
                    "undefined"
                };
                return Err(AppError {
                    name: "TypeError".to_owned(),
                    ..AppError::new(format!(
                        "Cannot read properties of {what} (reading 'includes')"
                    ))
                });
            }
            Some(_) => {
                return Err(AppError {
                    name: "TypeError".to_owned(),
                    ..AppError::new("entry.tags.includes is not a function")
                });
            }
        })
    }
}

impl From<&MemoryEntry> for FilterableEntry {
    fn from(entry: &MemoryEntry) -> Self {
        let base = &entry.base;
        let state = base.unified.as_deref();
        FilterableEntry {
            entry_type: entry.body.entry_type().map(|t| t.as_str().to_owned()),
            tags: base.tags.clone(),
            importance: base.importance.as_str().to_owned(),
            archived: base.archived,
            created_at: base.created_at,
            chat_id: base.chat_id.clone(),
            user_id: base.user_id.clone(),
            project_id: base.project_id.clone(),
            shared: base.shared,
            domain: state.and_then(|s| s.domain.clone()),
            tier: state.map(|s| s.tier.as_str().to_owned()),
            importance_score: state.map(|s| s.importance_score),
            expires_at: state.and_then(|s| s.expires_at),
            metadata: base.metadata.clone(),
            kept: Object::new(),
        }
    }
}

impl From<&UnifiedMemoryEntry> for FilterableEntry {
    fn from(entry: &UnifiedMemoryEntry) -> Self {
        let (base, state) = (&entry.base, &entry.state);
        FilterableEntry {
            entry_type: entry.body.entry_type().map(|t| t.as_str().to_owned()),
            tags: base.tags.clone(),
            importance: base.importance.as_str().to_owned(),
            archived: base.archived,
            created_at: base.created_at,
            chat_id: base.chat_id.clone(),
            user_id: base.user_id.clone(),
            project_id: base.project_id.clone(),
            shared: base.shared,
            domain: state.domain.clone(),
            tier: Some(state.tier.as_str().to_owned()),
            importance_score: Some(state.importance_score),
            expires_at: state.expires_at,
            metadata: base.metadata.clone(),
            kept: base.read_from.clone(),
        }
    }
}

/// Every filter any retrieval path understands, flattened.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RetrievalFilters {
    pub chat_id: Option<String>,
    pub entry_type: Option<String>,
    pub types: Option<Vec<String>>,
    pub tier: Option<String>,
    pub domain: Option<String>,
    pub min_importance: Option<f64>,
    pub include_expired: Option<bool>,
    pub tags: Option<Vec<JsString>>,
    pub importance: Option<Vec<String>>,
    pub include_archived: Option<bool>,
    pub after: Option<f64>,
    pub before: Option<f64>,
    pub scope: Option<MemoryScope>,
}

fn shared_fields(base: &BaseRetrievalOptions) -> RetrievalFilters {
    RetrievalFilters {
        types: base
            .types
            .as_ref()
            .map(|t| t.iter().map(|t| t.as_str().to_owned()).collect()),
        tags: base.tags.clone(),
        importance: base
            .importance
            .as_ref()
            .map(|i| i.iter().map(|i| i.as_str().to_owned()).collect()),
        include_archived: base.include_archived,
        after: base.after,
        before: base.before,
        scope: base.scope.clone(),
        ..RetrievalFilters::default()
    }
}

impl From<&RetrievalOptions> for RetrievalFilters {
    fn from(options: &RetrievalOptions) -> Self {
        let chat_id = match &options.mode {
            RetrievalMode::Chat(chat) => Some(chat.chat_id.clone()),
            _ => None,
        };
        RetrievalFilters {
            chat_id,
            ..shared_fields(&options.base)
        }
    }
}

impl From<&UnifiedMemoryQuery> for RetrievalFilters {
    fn from(query: &UnifiedMemoryQuery) -> Self {
        RetrievalFilters {
            chat_id: query.chat_id.clone(),
            entry_type: query.r#type.as_ref().map(|t| t.as_str().to_owned()),
            tier: query.tier.as_ref().map(|t| t.as_str().to_owned()),
            domain: query.domain.clone(),
            min_importance: query.min_importance,
            include_expired: query.include_expired,
            ..shared_fields(&query.base)
        }
    }
}

impl From<&RetrievalFilters> for RetrievalFilters {
    fn from(filters: &RetrievalFilters) -> Self {
        filters.clone()
    }
}

/// Normalises `RetrievalOptions` and `UnifiedMemoryQuery` into one [`RetrievalFilters`].
pub fn to_retrieval_filters<'a, S>(options: &'a S) -> RetrievalFilters
where
    RetrievalFilters: From<&'a S>,
{
    RetrievalFilters::from(options)
}

/// True when any filter that narrows the candidate set is active.
pub fn has_active_filters(filters: &RetrievalFilters) -> bool {
    filters.chat_id.is_some()
        || filters.entry_type.is_some()
        || filters.types.as_ref().is_some_and(|t| !t.is_empty())
        || filters.tier.is_some()
        || filters.domain.is_some()
        || filters.min_importance.is_some()
        || filters.tags.as_ref().is_some_and(|t| !t.is_empty())
        || filters.importance.as_ref().is_some_and(|i| !i.is_empty())
        || filters.include_archived == Some(false)
        || filters.after.is_some()
        || filters.before.is_some()
        || filters.scope.is_some()
}

/// `userId` or `projectId`: the top-level member, else the metadata key.
pub(crate) fn identity(
    direct: Option<&str>,
    kept: &Object,
    metadata: &Object,
    key: &str,
) -> Option<JsString> {
    let text = |members: &Object| match members.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    };
    let direct = match direct {
        Some(value) if !value.is_empty() && kept.get(key).is_none() => Some(value.into()),
        _ => text(kept),
    };
    direct.or_else(|| text(metadata))
}

fn entry_user(entry: &FilterableEntry) -> Option<JsString> {
    let direct = entry.user_id.as_deref();
    identity(direct, &entry.kept, &entry.metadata, "userId")
}

fn entry_project(entry: &FilterableEntry) -> Option<JsString> {
    let direct = entry.project_id.as_deref();
    identity(direct, &entry.kept, &entry.metadata, "projectId")
}

/// True when the entry was deliberately shared with every chat.
pub fn is_explicitly_shared(entry: &FilterableEntry) -> bool {
    entry.shared == Some(true) || entry.metadata.get("shared") == Some(&Value::Bool(true))
}

/// True when nobody recorded which chat owns the entry.
pub fn is_unowned_by_chat(entry: &FilterableEntry) -> bool {
    entry.kept.get("chatId").is_none()
        && entry
            .chat_id
            .as_deref()
            .is_none_or(|chat| chat == UNSCOPED_CHAT_ID)
}

fn is_project_knowledge_of_scope(entry: &FilterableEntry, scope: &MemoryScope) -> bool {
    if entry.entry_type.as_deref() != Some(PROJECT_MEMORY_TYPE) {
        return false;
    }
    let Some(project) = &scope.project_id else {
        return false;
    };
    entry_project(entry).is_some_and(|p| p == *project.as_str())
}

fn is_owned_by_scope_user(entry: &FilterableEntry, scope: &MemoryScope) -> bool {
    let Some(user) = &scope.user_id else {
        return false;
    };
    entry_user(entry).is_some_and(|u| u == *user.as_str())
}

/// Identity scope check.
pub fn matches_scope(entry: &FilterableEntry, scope: Option<&MemoryScope>) -> bool {
    let Some(scope) = scope else {
        return true;
    };
    if let Some(scope_chat) = &scope.chat_id
        && !is_explicitly_shared(entry)
        && !is_project_knowledge_of_scope(entry, scope)
        && !is_owned_by_scope_user(entry, scope)
    {
        if is_unowned_by_chat(entry) {
            if scope_chat != UNSCOPED_CHAT_ID {
                return false;
            }
        } else if !entry.is("chatId", entry.chat_id.as_ref(), scope_chat) {
            return false;
        }
    }
    if let Some(user) = &scope.user_id
        && entry_user(entry).is_some_and(|u| u != *user.as_str())
    {
        return false;
    }
    if let Some(project) = &scope.project_id
        && entry_project(entry).is_some_and(|p| p != *project.as_str())
    {
        return false;
    }
    true
}

fn project_type_allowed(entry: &FilterableEntry, filters: &RetrievalFilters) -> bool {
    if entry.entry_type.as_deref() != Some(PROJECT_MEMORY_TYPE) {
        return true;
    }
    if filters.entry_type.as_deref() == Some(PROJECT_MEMORY_TYPE) {
        return true;
    }
    let types = filters.types.as_deref().unwrap_or_default();
    if types.iter().any(|t| t == PROJECT_MEMORY_TYPE) {
        return true;
    }
    match filters.scope.as_ref().and_then(|s| s.project_id.as_ref()) {
        Some(project) => entry_project(entry).is_some_and(|p| p == *project.as_str()),
        None => false,
    }
}

/// The one filter every retrieval path applies. `now` defaults to `Date.now()`.
pub fn matches_retrieval_filters(
    entry: &FilterableEntry,
    filters: &RetrievalFilters,
    now: Option<f64>,
) -> Result<bool, AppError> {
    let now = now.unwrap_or_else(sb_rt::date_now);
    if let Some(wanted) = &filters.chat_id
        && entry.chat_id.is_some()
        && !entry.is("chatId", entry.chat_id.as_ref(), wanted)
    {
        return Ok(false);
    }
    if let Some(wanted) = &filters.entry_type
        && !entry.is("type", entry.entry_type.as_ref(), wanted)
    {
        return Ok(false);
    }
    if let Some(types) = filters.types.as_ref().filter(|t| !t.is_empty())
        && !entry.is_in("type", entry.entry_type.as_deref(), types)
    {
        return Ok(false);
    }
    if let Some(wanted) = &filters.tier
        && !entry.is("tier", entry.tier.as_ref(), wanted)
    {
        return Ok(false);
    }
    if let Some(wanted) = &filters.domain
        && !entry.is("domain", entry.domain.as_ref(), wanted)
    {
        return Ok(false);
    }
    if let Some(min) = filters.min_importance
        && entry
            .number("importanceScore", entry.importance_score)
            .unwrap_or(0.0)
            < min
    {
        return Ok(false);
    }
    if filters.include_expired != Some(true)
        && entry
            .number("expiresAt", entry.expires_at)
            .is_some_and(|at| now > at)
    {
        return Ok(false);
    }
    for tag in filters.tags.iter().flatten() {
        if !entry.has_tag(tag)? {
            return Ok(false);
        }
    }
    if let Some(importance) = filters.importance.as_ref().filter(|i| !i.is_empty())
        && !entry.is_in("importance", Some(&entry.importance), importance)
    {
        return Ok(false);
    }
    if filters.include_archived == Some(false)
        && entry.kept.get("archived").map_or(entry.archived, truthy)
    {
        return Ok(false);
    }
    if filters.after.is_some_and(|after| entry.created_at < after) {
        return Ok(false);
    }
    if filters
        .before
        .is_some_and(|before| entry.created_at > before)
    {
        return Ok(false);
    }
    if !project_type_allowed(entry, filters) {
        return Ok(false);
    }
    Ok(matches_scope(entry, filters.scope.as_ref()))
}
