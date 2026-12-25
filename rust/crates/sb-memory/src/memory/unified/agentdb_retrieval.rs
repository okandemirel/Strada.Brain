//! `memory/unified/agentdb-retrieval.ts`: semantic search, hybrid retrieval and MMR re-ranking.
//!
//! A hit holds the live entry of the map, or, where the content had to be sanitized, a copy
//! made at that moment.

use super::memory_store::js_thrown;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

use sb_contracts::AppError;
use sb_contracts::memory::memory_interface::{MemoryScope, RetrievalResult};
use sb_contracts::memory::unified::unified_memory_interface::{
    HybridOptions, MemoryTier, UnifiedMemoryConfig, UnifiedMemoryEntry, UnifiedMemoryQuery,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::sort_by;
use sb_log::log;
use sb_rt::{Thrown, detach, start, try_all};
use sb_security::security::prompt_injection::sanitize_retrieval_content;

use super::agentdb_sqlite::{
    EntryRef, SharedEntries, entry_ref, kept, numeric, provenance_of, thrown,
};
use super::agentdb_time::get_now;
use super::agentdb_vector::{embed_with_provenance, index_provenance};
use super::memory_store::AgentStore;
use crate::memory::retrieval_filters::{
    FilterableEntry, RetrievalFilters, has_active_filters, matches_retrieval_filters,
    to_retrieval_filters,
};
use crate::memory::text_index::{TextIndex, cosine_similarity, extract_terms};

/// A result: the entry and its score.
pub type Hit = RetrievalResult<EntryRef>;

/// Whose query vector did not fit the index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VectorSource {
    /// A supplied vector was set aside.
    Caller,
    /// The memory's own embedder answered at a size the index was not built for.
    Provider,
}

/// What the retrieval helpers need of a store (`AgentDBRetrievalContext`).
pub trait AgentDbRetrievalContext {
    fn config(&self) -> &UnifiedMemoryConfig;
    fn entries(&self) -> SharedEntries;
    fn hnsw_store(&self) -> Option<Rc<dyn AgentStore>>;
    fn text_index(&self) -> Rc<RefCell<TextIndex>>;
    fn search_times(&self) -> &RefCell<Vec<f64>>;
    /// Persists an entry after its access stats changed.
    fn persist_entry(&self, _entry: &EntryRef) -> Result<(), AppError> {
        Ok(())
    }
    fn on_query_vector_mismatch(&self, _source: VectorSource, _dimensions: f64) {}
}

fn hit(entry: EntryRef, score: f64) -> Hit {
    RetrievalResult {
        entry,
        score,
        match_reason: None,
        matched_terms: None,
    }
}

/// `extractTerms(entry.content)`, with the error a content that is no text gives.
pub(super) fn terms_of(entry: &UnifiedMemoryEntry) -> Result<Vec<String>, AppError> {
    let Some(content) = kept(entry, "content") else {
        return Ok(extract_terms(&entry.base.content.to_string_lossy()));
    };
    Err(AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(match content {
            Value::Undefined => "Cannot read properties of undefined (reading 'toLowerCase')",
            Value::Null => "Cannot read properties of null (reading 'toLowerCase')",
            _ => "text.toLowerCase is not a function",
        })
    })
}

/// `list.slice(0, end)`.
pub(super) fn slice_to<T>(mut list: Vec<T>, end: Option<f64>) -> Vec<T> {
    let Some(end) = end else {
        return list;
    };
    let length = list.len() as f64;
    let end = if end.is_nan() { 0.0 } else { end.trunc() };
    let end = if end < 0.0 {
        (length + end).max(0.0)
    } else {
        end.min(length)
    };
    list.truncate(end as usize);
    list
}

/// `Math.max`, which keeps a NaN.
pub(super) fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// `Math.min`, which keeps a NaN.
pub(super) fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

/// Every hit is sanitized whatever its length; an entry that needs no change stays the live one.
fn sanitize_result(found: Hit) -> Result<Hit, AppError> {
    let safe = {
        let entry = found.entry.borrow();
        if kept(&entry, "content").is_some() {
            None
        } else {
            let safe = sanitize_retrieval_content(entry.base.content.clone(), "agentdb-retrieval")
                .map_err(js_thrown)?;
            (safe != entry.base.content).then_some(safe)
        }
    };
    let Some(safe) = safe else {
        return Ok(found);
    };
    let mut copy = found.entry.borrow().clone();
    copy.base.content = safe;
    Ok(Hit {
        entry: entry_ref(copy),
        ..found
    })
}

fn sanitized(hits: Vec<Hit>) -> Result<Vec<Hit>, AppError> {
    hits.into_iter().map(sanitize_result).collect()
}

/// What `retrieveTFIDF` reads of its options.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TfidfOptions {
    pub filters: RetrievalFilters,
    pub limit: Option<f64>,
    pub min_score: Option<f64>,
}

impl TfidfOptions {
    /// The options of `UnifiedMemoryQuery`.
    pub fn of_query(options: &UnifiedMemoryQuery) -> Self {
        TfidfOptions {
            filters: to_retrieval_filters(options),
            limit: options.base.limit,
            min_score: options.base.min_score,
        }
    }
}

/// TF-IDF retrieval, and the text fallback every failure of the vector path lands on. It applies
/// the same filter as the vector path. `candidate` restricts the entries looked at.
pub fn retrieve_tfidf(
    ctx: &dyn AgentDbRetrievalContext,
    query: &JsString,
    options: &TfidfOptions,
    candidate: Option<&dyn Fn(&UnifiedMemoryEntry) -> bool>,
) -> Result<Vec<Hit>, AppError> {
    let limit = options.limit.unwrap_or(5.0);
    let min_score = options.min_score.unwrap_or(0.1);

    let query_terms = extract_terms(&query.to_string_lossy());
    if query_terms.is_empty() {
        return Ok(Vec::new());
    }

    let text_index = ctx.text_index();
    let query_vector = text_index.borrow().compute_tfidf(&query_terms);
    let now = sb_rt::date_now();

    let mut scored = Vec::new();
    let entries = ctx.entries().borrow().values();
    for entry in entries {
        let held = entry.borrow();
        if candidate.is_some_and(|wanted| !wanted(&held)) {
            continue;
        }
        let filterable = FilterableEntry::from(&*held);
        if !matches_retrieval_filters(&filterable, &options.filters, Some(now))? {
            continue;
        }
        let entry_vector = text_index.borrow().compute_tfidf(&terms_of(&held)?);
        let score = cosine_similarity(&query_vector, &entry_vector);
        if score >= min_score {
            scored.push(hit(entry.clone(), score));
        }
    }

    sort_by(&mut scored, |a, b| b.score - a.score);
    sanitized(slice_to(scored, Some(limit)))
}

// ---------------------------------------------------------------------------
// Rank fusion across scorers
// ---------------------------------------------------------------------------

/// Reciprocal-rank-fusion constant.
const RRF_K: f64 = 60.0;

const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

struct Fused {
    hit: Hit,
    weight: f64,
    primary_rank: f64,
}

/// Fuses lists made by different scorers: only a row's position in its list is compared.
/// `lists[0]` is the primary list and breaks ties.
fn fuse_ranked_lists(lists: [Vec<Hit>; 2]) -> Vec<Hit> {
    let count = lists.len() as f64;
    let mut fused: Vec<Fused> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    for (li, list) in lists.into_iter().enumerate() {
        for (rank, found) in list.into_iter().enumerate() {
            let id = found.entry.borrow().base.id.clone();
            let contribution = 1.0 / (RRF_K + rank as f64 + 1.0);
            let primary_rank = if li == 0 {
                rank as f64
            } else {
                MAX_SAFE_INTEGER
            };
            match places.get(&id).and_then(|at| fused.get_mut(*at)) {
                Some(existing) => {
                    existing.weight += contribution;
                    existing.primary_rank = existing.primary_rank.min(primary_rank);
                }
                None => {
                    places.insert(id, fused.len());
                    fused.push(Fused {
                        hit: found,
                        weight: contribution,
                        primary_rank,
                    });
                }
            }
        }
    }
    let max_weight = count / (RRF_K + 1.0);
    sort_by(&mut fused, |a, b| {
        let by_weight = b.weight - a.weight;
        if by_weight != 0.0 {
            by_weight
        } else {
            a.primary_rank - b.primary_rank
        }
    });
    fused
        .into_iter()
        .map(|f| Hit {
            score: f.weight / max_weight,
            ..f.hit
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Semantic retrieval
// ---------------------------------------------------------------------------

/// Counts one access for each entry the caller receives.
fn record_access(ctx: &dyn AgentDbRetrievalContext, hits: &[Hit]) -> Result<(), AppError> {
    let now = get_now();
    for found in hits {
        let id = found.entry.borrow().base.id.clone();
        let Some(entry) = ctx.entries().borrow().get(&id) else {
            continue;
        };
        {
            let mut held = entry.borrow_mut();
            let count = kept(&held, "accessCount").map_or(held.base.access_count, numeric);
            held.base.read_from.remove("accessCount");
            held.base.access_count = count + 1.0;
            held.base.read_from.remove("lastAccessedAt");
            held.base.last_accessed_at = Some(now);
        }
        ctx.persist_entry(&entry)?;
    }
    Ok(())
}

/// True when the row carries a vector the provider index cannot hold: another provenance than
/// the index's, or, when `dimensions` is given, another size.
pub fn awaiting_migration(
    entry: &UnifiedMemoryEntry,
    expected: &str,
    dimensions: Option<f64>,
) -> bool {
    let Some(embedding) = entry.base.embedding.as_ref().filter(|e| !e.is_empty()) else {
        return false;
    };
    if dimensions.is_some_and(|wanted| embedding.len() as f64 != wanted) {
        return true;
    }
    provenance_of(entry).is_some_and(|p| p != Value::Undefined && p != Value::from(expected))
}

fn has_awaiting_migration(ctx: &dyn AgentDbRetrievalContext, expected: &str, width: f64) -> bool {
    ctx.entries()
        .borrow()
        .values()
        .iter()
        .any(|e| awaiting_migration(&e.borrow(), expected, Some(width)))
}

/// Size of the vectors the index holds: the store's own when it reports one.
fn index_dimensions(ctx: &dyn AgentDbRetrievalContext) -> f64 {
    ctx.hnsw_store()
        .and_then(|store| store.dimensions())
        .filter(|reported| *reported > 0.0)
        .unwrap_or_else(|| ctx.config().dimensions)
}

/// Upper bound for the candidate window.
fn index_element_count(ctx: &dyn AgentDbRetrievalContext) -> f64 {
    // A count that throws or is no positive number falls back to the map.
    let size = ctx
        .hnsw_store()
        .and_then(|store| store.count())
        .and_then(Result::ok)
        .filter(|n| n.is_finite() && *n > 0.0)
        .unwrap_or_else(|| ctx.entries().borrow().len() as f64);
    size.max(1.0)
}

fn no_store() -> AppError {
    AppError {
        name: "TypeError".to_owned(),
        ..AppError::new("Cannot read properties of undefined (reading 'search')")
    }
}

/// HNSW-based semantic search with optional MMR. `count_access` is false for a caller that
/// re-ranks and records access for its own final set.
pub async fn retrieve_semantic(
    ctx: Rc<dyn AgentDbRetrievalContext>,
    query: JsString,
    options: UnifiedMemoryQuery,
    count_access: bool,
) -> Result<Vec<Hit>, AppError> {
    if ctx.hnsw_store().is_none() {
        return retrieve_tfidf(&*ctx, &query, &TfidfOptions::of_query(&options), None);
    }

    let started = Instant::now();

    // A caller's vector is taken to be of the index's provenance when it can be; otherwise the
    // memory embeds the query itself.
    let expected = index_provenance(ctx.config());
    let width = index_dimensions(&*ctx);
    let query_embedding: Vec<f64>;
    let query_provenance: String;
    let mut set_aside: Option<f64> = None;
    let fits = options.embedding.as_ref().is_some_and(|vector| {
        ctx.config().embedding_provider.is_some() && vector.len() as f64 == width
    });
    match &options.embedding {
        Some(vector) if fits => {
            query_embedding = vector.clone();
            query_provenance = expected.clone();
        }
        supplied => {
            if let Some(vector) = supplied {
                set_aside = Some(vector.len() as f64);
                // There is no text to embed instead.
                if query.is_empty() {
                    ctx.on_query_vector_mismatch(VectorSource::Caller, vector.len() as f64);
                    return retrieve_tfidf(&*ctx, &query, &TfidfOptions::of_query(&options), None);
                }
            }
            let embedded =
                start(embed_with_provenance(ctx.config().clone(), query.clone())).await?;
            query_embedding = embedded.embedding;
            query_provenance = embedded.provenance;
        }
    }

    if query_provenance != expected {
        // A histogram query vector is never compared against provider vectors.
        log!(
            Warn,
            "[AgentDBMemory] Query embedding provenance differs from index — using TF-IDF fallback",
            "queryProvenance" => query_provenance.as_str(),
            "indexProvenance" => expected.as_str()
        );
        return retrieve_tfidf(&*ctx, &query, &TfidfOptions::of_query(&options), None);
    }

    if query_embedding.len() as f64 != width {
        ctx.on_query_vector_mismatch(VectorSource::Provider, query_embedding.len() as f64);
        return retrieve_tfidf(&*ctx, &query, &TfidfOptions::of_query(&options), None);
    }
    // Reported only once the memory's own query fits.
    if let Some(dimensions) = set_aside {
        ctx.on_query_vector_mismatch(VectorSource::Caller, dimensions);
    }

    let filters = to_retrieval_filters(&options);
    let now = sb_rt::date_now();
    let limit = options.base.limit.unwrap_or(5.0);
    let filtered = has_active_filters(&filters);
    // The window widens fourfold per round until `limit` eligible hits are found or the index
    // is exhausted.
    let index_size = index_element_count(&*ctx);
    let mut candidate_count = js_max(1.0, limit * if filtered { 4.0 } else { 2.0 });

    // Kept apart from the text list below: the two are fused by rank, never sorted together.
    let mut vector_hits: Vec<Hit> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    loop {
        let store = ctx.hnsw_store().ok_or_else(no_store)?;
        let found = start(store.search(&query_embedding, candidate_count)).await?;

        for candidate in &found {
            if !seen.insert(candidate.id.clone()) {
                continue;
            }
            let Some(entry) = ctx.entries().borrow().get(&candidate.id) else {
                continue;
            };
            {
                let held = entry.borrow();
                // A vector of another embedder is not scored against this query.
                let foreign = provenance_of(&held).is_some_and(|p| {
                    p != Value::Undefined && p != Value::from(query_provenance.as_str())
                });
                if foreign {
                    continue;
                }
                let filterable = FilterableEntry::from(&*held);
                if !matches_retrieval_filters(&filterable, &filters, Some(now))? {
                    continue;
                }
            }
            vector_hits.push(hit(entry, candidate.score));
        }

        if vector_hits.len() as f64 >= limit || !filtered {
            break;
        }
        if (found.len() as f64) < candidate_count || candidate_count >= index_size {
            break;
        }
        candidate_count = js_min(candidate_count * 4.0, index_size);
    }

    // While vectors of another origin are being re-embedded, those rows are served through the
    // text path. Rows with no vector at all are left to the text-only paths.
    let mut text_hits: Vec<Hit> = Vec::new();
    if !query.is_empty() && has_awaiting_migration(&*ctx, &expected, width) {
        let awaiting =
            |entry: &UnifiedMemoryEntry| awaiting_migration(entry, &expected, Some(width));
        let mut text_options = TfidfOptions::of_query(&options);
        text_options.limit = Some(limit);
        for found in retrieve_tfidf(&*ctx, &query, &text_options, Some(&awaiting))? {
            let id = found.entry.borrow().base.id.clone();
            if seen.insert(id) {
                text_hits.push(found);
            }
        }
    }

    sort_by(&mut vector_hits, |a, b| b.score - a.score);

    // Rank fusion only when both scorers contributed.
    let results = if !vector_hits.is_empty() && !text_hits.is_empty() {
        fuse_ranked_lists([vector_hits, text_hits])
    } else if !text_hits.is_empty() {
        text_hits
    } else {
        vector_hits
    };

    {
        let mut times = ctx.search_times().borrow_mut();
        times.push(started.elapsed().as_secs_f64() * 1000.0);
        if times.len() > 100 {
            times.remove(0);
        }
    }

    let selected = if options.use_mmr == Some(true) {
        apply_mmr(
            results,
            &query_embedding,
            options.mmr_lambda.unwrap_or(0.5),
            limit,
            Some(&expected),
        )?
    } else {
        slice_to(results, Some(limit))
    };
    if count_access {
        record_access(&*ctx, &selected)?;
    }
    sanitized(selected)
}

// ---------------------------------------------------------------------------
// Hybrid retrieval
// ---------------------------------------------------------------------------

/// Combined semantic and keyword search with weighted merging. A failure gives no results.
pub async fn retrieve_hybrid(
    ctx: Rc<dyn AgentDbRetrievalContext>,
    query: JsString,
    options: Option<HybridOptions>,
) -> Vec<Hit> {
    match hybrid(ctx, query, options.unwrap_or_default()).await {
        Ok(hits) => hits,
        Err(error) => {
            log!(
                Error,
                "[AgentDBMemory] Hybrid retrieval failed",
                "error" => thrown(&error.name, &error.message)
            );
            Vec::new()
        }
    }
}

async fn hybrid(
    ctx: Rc<dyn AgentDbRetrievalContext>,
    query: JsString,
    options: HybridOptions,
) -> Result<Vec<Hit>, AppError> {
    // The same filters on both halves.
    let limit = options.limit.unwrap_or(5.0);
    let mut shared = UnifiedMemoryQuery {
        tier: options.tier.clone(),
        ..UnifiedMemoryQuery::default()
    };
    shared.base.limit = Some(limit * 2.0);
    shared.base.scope = options.scope.clone();

    let semantic = start(retrieve_semantic(ctx.clone(), query.clone(), shared, false));
    let found = retrieve_tfidf(
        &*ctx,
        &query,
        &TfidfOptions {
            filters: text_filters(options.tier, options.scope),
            limit: Some(limit * 2.0),
            min_score: None,
        },
        None,
    );
    let text = sb_rt::Task::pending();
    match found {
        Ok(found) => text.settle(Ok(found)),
        Err(error) => {
            // Nobody waits for the other half now.
            detach("retrieveHybrid", async move {
                let left = semantic.await;
                left.map(drop)
                    .map_err(|e| Thrown(thrown(&e.name, &e.message)))
            });
            return Err(error);
        }
    }
    let both = try_all(vec![semantic, text]).await?;
    let mut both = both.into_iter();
    let (semantic_results, text_results) = (
        both.next().unwrap_or_default(),
        both.next().unwrap_or_default(),
    );

    let semantic_weight = options.semantic_weight.unwrap_or(0.7);
    let text_weight = 1.0 - semantic_weight;

    // A `Map`: the order of first insertion, a later `set` of a key replacing its value.
    let mut merged: Vec<Hit> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    for found in semantic_results {
        let id = found.entry.borrow().base.id.clone();
        let weighted = hit(found.entry, found.score * semantic_weight);
        match places.get(&id).and_then(|at| merged.get_mut(*at)) {
            Some(existing) => *existing = weighted,
            None => {
                places.insert(id, merged.len());
                merged.push(weighted);
            }
        }
    }
    for found in text_results {
        let id = found.entry.borrow().base.id.clone();
        match places.get(&id).and_then(|at| merged.get_mut(*at)) {
            Some(existing) => existing.score += found.score * text_weight,
            None => {
                places.insert(id, merged.len());
                merged.push(hit(found.entry, found.score * text_weight));
            }
        }
    }

    sort_by(&mut merged, |a, b| b.score - a.score);
    let hits = slice_to(merged, Some(limit));
    record_access(&*ctx, &hits)?;
    Ok(hits)
}

fn text_filters(tier: Option<MemoryTier>, scope: Option<MemoryScope>) -> RetrievalFilters {
    RetrievalFilters {
        tier: tier.map(|t| t.as_str().to_owned()),
        scope,
        ..RetrievalFilters::default()
    }
}

// ---------------------------------------------------------------------------
// MMR (Maximal Marginal Relevance)
// ---------------------------------------------------------------------------

/// Jaccard overlap of the two contents' terms, for a pair whose vectors are not comparable.
fn term_overlap(a: &UnifiedMemoryEntry, b: &UnifiedMemoryEntry) -> Result<f64, AppError> {
    let terms_a: HashSet<String> = terms_of(a)?.into_iter().collect();
    let terms_b: HashSet<String> = terms_of(b)?.into_iter().collect();
    if terms_a.is_empty() || terms_b.is_empty() {
        return Ok(0.0);
    }
    let shared = terms_a.intersection(&terms_b).count() as f64;
    Ok(shared / (terms_a.len() as f64 + terms_b.len() as f64 - shared))
}

/// The row's embedding, when it is comparable to the query's.
fn comparable_vector<'a>(
    entry: &'a UnifiedMemoryEntry,
    expected: Option<&str>,
) -> Option<&'a Vec<f64>> {
    let embedding = entry.base.embedding.as_ref().filter(|e| !e.is_empty())?;
    if expected.is_some_and(|expected| awaiting_migration(entry, expected, None)) {
        return None;
    }
    Some(embedding)
}

fn mmr_redundancy(
    a: &UnifiedMemoryEntry,
    b: &UnifiedMemoryEntry,
    expected: Option<&str>,
) -> Result<f64, AppError> {
    match (
        comparable_vector(a, expected),
        comparable_vector(b, expected),
    ) {
        (Some(va), Some(vb)) if va.len() == vb.len() => {
            let (dot, norm_a, norm_b) = sb_retrieval::rag::vector_math::dot_and_norms(va, vb);
            Ok(dot / (norm_a.sqrt() * norm_b.sqrt() + 1e-10))
        }
        _ => term_overlap(a, b),
    }
}

/// Re-ranks for diverse results. With `expected_provenance`, vectors are compared only between
/// rows of that space; without it every vector is compared.
pub fn apply_mmr(
    results: Vec<Hit>,
    _query_embedding: &[f64],
    lambda: f64,
    limit: f64,
    expected_provenance: Option<&str>,
) -> Result<Vec<Hit>, AppError> {
    let mut selected: Vec<Hit> = Vec::new();
    let mut remaining = results;

    while (selected.len() as f64) < limit && !remaining.is_empty() {
        let mut best_score = f64::NEG_INFINITY;
        let mut best_index = 0;

        for (i, result) in remaining.iter().enumerate() {
            let relevance = result.score;
            let mut max_sim = 0.0;
            for chosen in &selected {
                let similarity = mmr_redundancy(
                    &result.entry.borrow(),
                    &chosen.entry.borrow(),
                    expected_provenance,
                )?;
                max_sim = js_max(max_sim, similarity);
            }
            let score = lambda * relevance - (1.0 - lambda) * max_sim;
            if score > best_score {
                best_score = score;
                best_index = i;
            }
        }

        selected.push(remaining.remove(best_index));
    }

    Ok(selected)
}
