//! Retrieval: the signatures translated, the results normalised, filtered and ordered.

use sb_contracts::AppError;
use sb_contracts::memory::memory_interface::{
    BaseRetrievalOptions, ChatMode, ChatSearchOptions, ConversationMemoryEntry, MemoryEntry,
    RetrievalMode, RetrievalOptions, RetrievalResult, SortOrder,
};
use sb_contracts::memory::unified::unified_memory_interface::{
    HybridOptions, MemoryTier, UnifiedMemoryQuery,
};
use sb_js::json::Value;
use sb_js::{JsString, sort_by};
use sb_rt::{Task, start, try_all};

use super::super::agentdb_retrieval::{Hit, js_max, slice_to};
use super::super::agentdb_sqlite::{EntryRef, numeric, truthy};
use super::entry_codec::{is_conversation_of, normalize_entry, type_of, undefined_entry};
use super::{AdaptedMemory, AgentDbAdapter};
use crate::memory::retrieval_filters::FilterableEntry;

const MEMORY_TIERS: [MemoryTier; 3] = [
    MemoryTier::Working,
    MemoryTier::Ephemeral,
    MemoryTier::Persistent,
];

/// The members of the options the results are filtered and ordered by.
#[derive(Default)]
struct PostOptions<'a> {
    base: Option<&'a BaseRetrievalOptions>,
    limit: Option<f64>,
    min_score: Option<f64>,
}

impl<'a> From<&'a BaseRetrievalOptions> for PostOptions<'a> {
    fn from(base: &'a BaseRetrievalOptions) -> Self {
        PostOptions {
            base: Some(base),
            limit: base.limit,
            min_score: base.min_score,
        }
    }
}

fn expand_limit(limit: Option<f64>) -> Option<f64> {
    limit.map(|limit| js_max(limit * 2.0, limit))
}

/// A result whose entry `normalizeEntry` may have made `undefined`.
struct Normalized {
    entry: Option<MemoryEntry>,
    raw: EntryRef,
    result: Hit,
}

impl<M: AdaptedMemory> AgentDbAdapter<M> {
    pub(super) async fn retrieve_results(
        self,
        options: RetrievalOptions,
    ) -> Result<Vec<RetrievalResult>, AppError> {
        if let RetrievalMode::Chat(chat) = &options.mode {
            let search = ChatSearchOptions {
                base: BaseRetrievalOptions {
                    limit: options.base.limit,
                    min_score: options.base.min_score,
                    scope: options.base.scope.clone(),
                    ..BaseRetrievalOptions::default()
                },
                query: chat.query.clone(),
            };
            let chat_id = chat.chat_id.clone();
            let this = self.clone();
            let found =
                start(async move { this.chat_results(chat_id, Some(search)).await }).await?;
            return Ok(found
                .into_iter()
                .map(|r| RetrievalResult {
                    entry: r.entry.widen(),
                    score: r.score,
                    match_reason: r.match_reason,
                    matched_terms: r.matched_terms,
                })
                .collect());
        }

        let query = match &options.mode {
            RetrievalMode::Text(mode) => mode.query.clone(),
            RetrievalMode::Semantic(mode) => mode.query.clone(),
            RetrievalMode::Hybrid(mode) => mode.query.clone(),
            RetrievalMode::Type(mode) => mode.query.clone().unwrap_or_default(),
            RetrievalMode::Chat(_) => JsString::from(""),
        };

        let results = match &options.mode {
            RetrievalMode::Hybrid(mode) if !query.is_empty() => {
                start(self.agentdb.retrieve_hybrid(
                    &query,
                    HybridOptions {
                        limit: expand_limit(options.base.limit),
                        semantic_weight: mode.semantic_weight,
                        scope: options.base.scope.clone(),
                        ..HybridOptions::default()
                    },
                ))
                .await?
            }
            mode if matches!(mode, RetrievalMode::Type(_)) || query.is_empty() => {
                start(self.agentdb.retrieve(&query, &options)).await?
            }
            mode => {
                let embedding = match mode {
                    RetrievalMode::Semantic(mode) => mode.embedding.clone(),
                    _ => None,
                };
                // The identity scope and the type filter travel into the vector path and its
                // text fallback.
                start(self.agentdb.retrieve_semantic(
                    &query,
                    UnifiedMemoryQuery {
                        base: BaseRetrievalOptions {
                            limit: expand_limit(options.base.limit),
                            scope: options.base.scope.clone(),
                            types: options.base.types.clone(),
                            ..BaseRetrievalOptions::default()
                        },
                        embedding,
                        ..UnifiedMemoryQuery::default()
                    },
                ))
                .await?
            }
        };

        post_process(results, &PostOptions::from(&options.base)).map(|(found, _)| found)
    }

    pub(super) async fn chat_results(
        self,
        chat_id: String,
        options: Option<ChatSearchOptions>,
    ) -> Result<Vec<RetrievalResult<ConversationMemoryEntry>>, AppError> {
        let options = options.unwrap_or_default();
        let Some(query) = options.query.clone().filter(|q| !q.is_empty()) else {
            let this = self.clone();
            let entries = start(async move { this.list_all_entries().await }).await?;
            let mut found = Vec::new();
            for entry in entries {
                let Some(entry) = entry else {
                    return Err(undefined_entry("type"));
                };
                if let Some(entry) = is_conversation_of(entry, &chat_id) {
                    found.push(entry);
                }
            }
            sort_by(&mut found, |a, b| b.base.created_at - a.base.created_at);
            return Ok(slice_to(found, options.base.limit)
                .into_iter()
                .map(|entry| RetrievalResult {
                    entry,
                    score: 1.0,
                    match_reason: None,
                    matched_terms: None,
                })
                .collect());
        };

        let results = start(self.agentdb.retrieve(
            &query,
            &RetrievalOptions {
                base: BaseRetrievalOptions {
                    limit: expand_limit(options.base.limit),
                    scope: options.base.scope.clone(),
                    ..BaseRetrievalOptions::default()
                },
                mode: RetrievalMode::Chat(ChatMode {
                    chat_id: chat_id.clone(),
                    query: Some(query.clone()),
                }),
            },
        ))
        .await?;

        let (filtered, unknown) = post_process(
            results,
            &PostOptions {
                base: None,
                limit: options.base.limit,
                min_score: options.base.min_score,
            },
        )?;
        // Reading the type of an `undefined` entry.
        if unknown {
            return Err(undefined_entry("type"));
        }
        let mut kept = Vec::new();
        for result in filtered {
            if let Some(entry) = is_conversation_of(result.entry, &chat_id) {
                kept.push(RetrievalResult {
                    entry,
                    score: result.score,
                    match_reason: result.match_reason,
                    matched_terms: result.matched_terms,
                });
            }
        }
        let end = options.base.limit.unwrap_or(kept.len() as f64);
        Ok(slice_to(kept, Some(end)))
    }

    /// Every entry of the three tiers, normalised; `None` for one `normalizeEntry` gives
    /// nothing for.
    async fn list_all_entries(self) -> Result<Vec<Option<MemoryEntry>>, AppError> {
        let this = self.clone();
        let raw = start(async move { this.list_raw_entries().await }).await?;
        Ok(raw
            .iter()
            .map(|entry| normalize_entry(&entry.borrow()))
            .collect())
    }

    async fn list_raw_entries(self) -> Result<Vec<EntryRef>, AppError> {
        let tiers: Vec<Task<Result<Vec<EntryRef>, AppError>>> = MEMORY_TIERS
            .into_iter()
            .map(|tier| start(self.agentdb.get_by_tier(tier)))
            .collect();
        let by_tier = try_all(tiers).await?;
        let mut seen = std::collections::HashSet::new();
        Ok(by_tier
            .into_iter()
            .flatten()
            .filter(|entry| seen.insert(entry.borrow().base.id.clone()))
            .collect())
    }
}

/// The second value says that a result handed on has no entry in the original (`undefined`).
fn post_process(
    results: Vec<Hit>,
    options: &PostOptions<'_>,
) -> Result<(Vec<RetrievalResult>, bool), AppError> {
    let mut normalized = Vec::new();
    for result in results {
        let entry = normalize_entry(&result.entry.borrow());
        let item = Normalized {
            entry,
            raw: result.entry.clone(),
            result,
        };
        if matches_filters(&item, options)? {
            normalized.push(item);
        }
    }

    let sort = options.base.and_then(|b| b.sort_by);
    let mut failed: Option<AppError> = None;
    sort_by(&mut normalized, |a, b| {
        let key = |item: &Normalized, name: &str, failed: &mut Option<AppError>| {
            let Some(entry) = &item.entry else {
                failed.get_or_insert_with(|| undefined_entry(name));
                return f64::NAN;
            };
            if name == "createdAt" {
                entry.base.created_at
            } else {
                entry
                    .base
                    .read_from
                    .get("accessCount")
                    .map_or(entry.base.access_count, numeric)
            }
        };
        match sort {
            Some(SortOrder::Newest) => {
                let newer = key(b, "createdAt", &mut failed);
                newer - key(a, "createdAt", &mut failed)
            }
            Some(SortOrder::Oldest) => {
                let older = key(a, "createdAt", &mut failed);
                older - key(b, "createdAt", &mut failed)
            }
            Some(SortOrder::MostAccessed) => {
                let more = key(b, "accessCount", &mut failed);
                more - key(a, "accessCount", &mut failed)
            }
            _ => b.result.score - a.result.score,
        }
    });
    if let Some(error) = failed {
        return Err(error);
    }

    let end = options.limit.unwrap_or(normalized.len() as f64);
    let kept = slice_to(normalized, Some(end));
    let unknown = kept.iter().any(|item| item.entry.is_none());
    let kept = kept
        .into_iter()
        .map(|item| RetrievalResult {
            // An entry of no known type: the original hands on `undefined`, the port the entry
            // as the store holds it.
            entry: item
                .entry
                .unwrap_or_else(|| item.raw.borrow().clone().into_memory_entry()),
            score: item.result.score,
            match_reason: item.result.match_reason,
            matched_terms: item.result.matched_terms,
        })
        .collect();
    Ok((kept, unknown))
}

fn matches_filters(item: &Normalized, options: &PostOptions<'_>) -> Result<bool, AppError> {
    if options.min_score.is_some_and(|min| item.result.score < min) {
        return Ok(false);
    }
    let Some(base) = options.base else {
        return Ok(true);
    };
    let entry = item.entry.as_ref();
    let read = |name: &str| entry.ok_or_else(|| undefined_entry(name));
    if let Some(tags) = base.tags.as_ref().filter(|t| !t.is_empty()) {
        let entry = read("tags")?;
        let filterable = FilterableEntry {
            tags: entry.base.tags.clone(),
            kept: entry.base.read_from.clone(),
            ..FilterableEntry::default()
        };
        for tag in tags {
            if !filterable.has_tag(tag)? {
                return Ok(false);
            }
        }
    }
    if let Some(types) = base.types.as_ref().filter(|t| !t.is_empty()) {
        let entry = read("type")?;
        if !type_of(entry).is_some_and(|t| types.iter().any(|w| w.as_str() == t)) {
            return Ok(false);
        }
    }
    if let Some(importance) = &base.importance {
        let entry = read("importance")?;
        if entry.base.read_from.get("importance").is_some()
            || !importance.contains(&entry.base.importance)
        {
            return Ok(false);
        }
    }
    if base.include_archived == Some(false) {
        let entry = read("archived")?;
        if entry
            .base
            .read_from
            .get("archived")
            .map_or(entry.base.archived, truthy)
        {
            return Ok(false);
        }
    }
    if let Some(after) = base.after.filter(|t| truthy(&Value::Number(*t)))
        && read("createdAt")?.base.created_at < after
    {
        return Ok(false);
    }
    if let Some(before) = base.before.filter(|t| truthy(&Value::Number(*t)))
        && read("createdAt")?.base.created_at > before
    {
        return Ok(false);
    }
    Ok(true)
}
