//! `vault/query-pipeline.ts`.

use std::collections::HashMap;

/// One entry of a ranked list.
#[derive(Clone, Debug, PartialEq)]
pub struct Ranked {
    pub chunk_id: String,
    pub score: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fused {
    pub chunk_id: String,
    pub rrf: f64,
    pub fts_rank: Option<f64>,
    pub hnsw_rank: Option<f64>,
}

/// Reciprocal rank fusion of two ranked lists, best first.
pub fn rrf_fuse(fts: &[Ranked], hnsw: &[Ranked], k: f64) -> Vec<Fused> {
    let mut fused: Vec<Fused> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for (list, from_fts) in [(fts, true), (hnsw, false)] {
        for (index, entry) in list.iter().enumerate() {
            let rank = index as f64 + 1.0;
            let slot = *at.entry(entry.chunk_id.as_str()).or_insert_with(|| {
                fused.push(Fused {
                    chunk_id: entry.chunk_id.clone(),
                    rrf: 0.0,
                    fts_rank: None,
                    hnsw_rank: None,
                });
                fused.len() - 1
            });
            if let Some(found) = fused.get_mut(slot) {
                found.rrf += 1.0 / (k + rank);
                if from_fts {
                    found.fts_rank = Some(rank);
                } else {
                    found.hnsw_rank = Some(rank);
                }
            }
        }
    }
    sb_js::sort_by(&mut fused, |a, b| b.rrf - a.rrf);
    fused
}

/// How many more candidates a filtered query fetches, and the ceiling on that.
const FILTER_OVERFETCH: f64 = 5.0;
const MAX_FETCH_K: f64 = 200.0;

/// Candidates to retrieve for `top_k` results: more when a filter will drop some afterwards.
/// `lang_filter_len` is the length of `langFilter`, `has_path_glob` the truth of `pathGlob`.
pub fn candidate_fetch_k(top_k: f64, lang_filter_len: usize, has_path_glob: bool) -> f64 {
    if lang_filter_len == 0 && !has_path_glob {
        return top_k;
    }
    let wide = top_k * FILTER_OVERFETCH;
    // `Math.min`: NaN stays NaN.
    if wide.is_nan() {
        wide
    } else {
        wide.min(MAX_FETCH_K)
    }
}

/// `packByBudget`: what was kept and what was dropped.
#[derive(Clone, Debug, PartialEq)]
pub struct Packed<T> {
    pub kept: Vec<T>,
    pub dropped: Vec<T>,
}

/// Takes items in order while their token counts fit the budget.
pub fn pack_by_budget<T>(
    items: impl IntoIterator<Item = T>,
    budget: f64,
    token_count: impl Fn(&T) -> f64,
) -> Packed<T> {
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    let mut used = 0.0;
    for item in items {
        let count = token_count(&item);
        if used + count <= budget {
            used += count;
            kept.push(item);
        } else {
            dropped.push(item);
        }
    }
    Packed { kept, dropped }
}
