//! `query` and `stats`, which both vaults share.

use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::{
    VaultChunk, VaultHit, VaultHitScores, VaultQuery, VaultQueryResult, VaultStats,
};
use sb_js::json::Value;
use sb_rt::start;

use crate::vault::discovery::answered;

use super::super::fts_query::escape_fts_query;
use super::super::glob_match::compile_path_glob;
use super::super::node;
use super::super::ppr::{PprOptions, run_ppr};
use super::super::query_pipeline::{Ranked, candidate_fetch_k, pack_by_budget, rrf_fuse};
use super::super::vault_core::VaultCore;

/// `array.slice(0, end)`.
fn slice_to<T>(mut items: Vec<T>, end: f64) -> Vec<T> {
    let len = items.len() as f64;
    let end = if end.is_nan() { 0.0 } else { end.trunc() };
    let end = if end < 0.0 {
        (len + end).max(0.0)
    } else {
        end.min(len)
    };
    items.truncate(end as usize);
    items
}

fn chunk_id_of(payload: Option<&Value>) -> Option<String> {
    match payload? {
        Value::Object(o) => o
            .get("chunkId")
            .and_then(Value::as_str)
            .map(sb_js::JsString::to_string_lossy),
        _ => None,
    }
}

pub(crate) async fn query(
    core: Rc<VaultCore>,
    q: VaultQuery,
) -> Result<VaultQueryResult, AppError> {
    let top_k = q.top_k.unwrap_or(20.0);
    // The filters constrain the candidates: over-fetch while one is active, and cut to `top_k`
    // only after filtering.
    let lang_filter_len = q.lang_filter.as_ref().map_or(0, Vec::len);
    let path_glob = q.path_glob.as_ref().filter(|g| !g.is_empty());
    let fetch_k = candidate_fetch_k(top_k, lang_filter_len, path_glob.is_some());
    #[cfg(feature = "test-hooks")]
    core.fts_limits.borrow_mut().push(fetch_k);
    let fts: Vec<Ranked> = core
        .store
        .search_fts(&escape_fts_query(&q.text)?, fetch_k)
        .into_iter()
        .map(|hit| Ranked {
            chunk_id: hit.chunk_id,
            score: hit.score,
        })
        .collect();
    // A non-semantic store is neither embedded for nor searched.
    let hnsw: Vec<Ranked> = if core.adapter.is_semantic() {
        let adapter = core.adapter.clone();
        let text = q.text.clone();
        start(async move { adapter.search(&text, fetch_k).await })
            .await
            .into_iter()
            .filter_map(|hit| {
                chunk_id_of(hit.payload.as_ref()).map(|chunk_id| Ranked {
                    chunk_id,
                    score: hit.score,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let fused = rrf_fuse(&fts, &hnsw, 60.0);

    let mut ranked: Vec<String> = fused.iter().map(|f| f.chunk_id.clone()).collect();
    // Personalized PageRank re-ranks when there are focus files.
    if let Some(focus) = q.focus_files.as_ref().filter(|f| !f.is_empty()) {
        let mut seeds = Vec::new();
        for path in focus {
            // SQLite text is UTF-8: a lone surrogate is bound as U+FFFD.
            for symbol in core.store.list_symbols_for_path(&path.to_string_lossy())? {
                seeds.push(symbol.symbol_id);
            }
        }
        if !seeds.is_empty() {
            let options = PprOptions {
                damping: Some(0.15),
                iterations: Some(10.0),
                epsilon: Some(1e-6),
            };
            let scores: LinkedHashMap<String, f64> =
                run_ppr(&core.cached_edges()?, &seeds, options)
                    .into_iter()
                    .collect();
            let mut boosted = Vec::new();
            for f in &fused {
                let Some(chunk) = core.store.get_chunk(&f.chunk_id)? else {
                    boosted.push((f.chunk_id.clone(), f.rrf));
                    continue;
                };
                let boost = core
                    .store
                    .list_symbols_for_path(&chunk.path)?
                    .iter()
                    .filter(|s| s.start_line <= chunk.end_line && s.end_line >= chunk.start_line)
                    .fold(0.0_f64, |max, s| {
                        max.max(scores.get(&s.symbol_id).copied().unwrap_or(0.0))
                    });
                boosted.push((f.chunk_id.clone(), f.rrf + 0.5 * boost));
            }
            sb_js::sort_by(&mut boosted, |a, b| b.1 - a.1);
            ranked = boosted.into_iter().map(|(id, _)| id).collect();
        }
    }

    let mut chunks: Vec<VaultChunk> = Vec::new();
    for id in &ranked {
        if let Some(chunk) = core.store.get_chunk(id)? {
            chunks.push(chunk);
        }
    }
    if let Some(langs) = q.lang_filter.as_ref().filter(|l| !l.is_empty()) {
        let mut kept = Vec::new();
        for chunk in chunks {
            if let Some(file) = core.store.get_file(&chunk.path)?
                && langs.iter().any(|lang| lang == file.lang.as_str())
            {
                kept.push(chunk);
            }
        }
        chunks = kept;
    }
    if let Some(glob) = path_glob {
        let matches = compile_path_glob(glob)?;
        chunks.retain(|c| matches.matches_str(&c.path));
    }
    let chunks = slice_to(chunks, top_k);

    let budget = q.budget_tokens.unwrap_or(f64::INFINITY);
    let packed = pack_by_budget(chunks, budget, |c| c.token_count);
    let budget_used = packed.kept.iter().fold(0.0, |a, c| a + c.token_count);
    let score_of =
        |list: &[Ranked], id: &str| list.iter().find(|x| x.chunk_id == id).map(|x| x.score);
    let hits = packed
        .kept
        .into_iter()
        .filter_map(|chunk| {
            let rrf = fused.iter().find(|x| x.chunk_id == chunk.chunk_id)?.rrf;
            Some(VaultHit {
                scores: VaultHitScores {
                    fts: score_of(&fts, &chunk.chunk_id),
                    hnsw: score_of(&hnsw, &chunk.chunk_id),
                    rrf,
                },
                chunk,
            })
        })
        .collect();
    Ok(VaultQueryResult {
        hits,
        budget_used,
        truncated: !packed.dropped.is_empty(),
    })
}

pub(crate) async fn stats(core: Rc<VaultCore>) -> Result<VaultStats, AppError> {
    let files = core.store.list_files(None)?;
    let chunk_count = core.store.chunk_count()?;
    let mut last_indexed_at: Option<f64> = None;
    for file in &files {
        if last_indexed_at.is_none_or(|last| file.indexed_at > last) {
            last_indexed_at = Some(file.indexed_at);
        }
    }
    let db = answered(node::stat(&core.db_path)).await.ok();
    Ok(VaultStats {
        file_count: files.len() as f64,
        symbol_count: core.store.symbol_count()?,
        chunk_count,
        last_indexed_at,
        db_bytes: db.map_or(0.0, |s| s.len() as f64),
    })
}
