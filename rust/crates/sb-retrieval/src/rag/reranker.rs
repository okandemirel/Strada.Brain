//! `rag/reranker.ts`: raw vector hits weighed with keyword overlap and structural hints.

use sb_contracts::rag::types::{
    Chunk, ChunkBody, ChunkKind, CodeChunkKind, SearchResult, VectorSearchHit, is_code_chunk,
};

/// What a caller overrides of the default weights.
#[derive(Clone, Copy, Debug, Default)]
pub struct RerankerConfig {
    pub vector_weight: Option<f64>,
    pub keyword_weight: Option<f64>,
    pub structural_weight: Option<f64>,
}

/// A candidate: a hit of a store (`score`) or an earlier result (`vectorScore`).
#[derive(Clone, Debug)]
pub enum Candidate {
    Hit(VectorSearchHit),
    Result(SearchResult),
}

impl From<VectorSearchHit> for Candidate {
    fn from(hit: VectorSearchHit) -> Self {
        Self::Hit(hit)
    }
}

impl From<SearchResult> for Candidate {
    fn from(result: SearchResult) -> Self {
        Self::Result(result)
    }
}

/// Lower-cased, split on everything but `a-z0-9`, terms of under two characters dropped.
pub(crate) fn extract_query_terms(query: &str) -> Vec<String> {
    sb_js::to_lower_case(query)
        .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|t| sb_js::len16(t) >= 2)
        .map(str::to_owned)
        .collect()
}

/// The fraction of the terms that are in the content, case ignored.
pub(crate) fn compute_keyword_score(content: &str, terms: &[String]) -> f64 {
    if terms.is_empty() {
        return 0.0;
    }
    let lower = sb_js::to_lower_case(content);
    let matched = terms.iter().filter(|t| lower.contains(t.as_str())).count();
    matched as f64 / terms.len() as f64
}

/// The boost for Unity and ECS C# code, at most 1.
fn compute_structural_score(chunk: &Chunk, terms: &[String]) -> f64 {
    let mut score = 0.0;
    if matches!(
        chunk.kind(),
        ChunkKind::Code(CodeChunkKind::Class | CodeChunkKind::Struct)
    ) {
        score += 0.3;
    }
    if is_code_chunk(chunk)
        && let ChunkBody::Code(code) = &chunk.body
        && let Some(symbol) = code.symbol.as_ref().filter(|s| !s.is_empty())
    {
        let symbol = symbol.to_string_lossy();
        let lower = sb_js::to_lower_case(&symbol);
        if terms.iter().any(|t| lower.contains(t.as_str())) {
            score += 0.5;
        }
        if symbol.ends_with("System") {
            score += 0.1;
        }
    }
    if chunk.base.content.to_string_lossy().contains("IComponent") {
        score += 0.2;
    }
    f64::min(score, 1.0)
}

/// The candidates re-weighed, best `final_score` first.
pub fn rerank_results(
    candidates: &[Candidate],
    query: &str,
    config: Option<RerankerConfig>,
) -> Vec<SearchResult> {
    if candidates.is_empty() {
        return Vec::new();
    }
    let config = config.unwrap_or_default();
    let vector_weight = config.vector_weight.unwrap_or(0.6);
    let keyword_weight = config.keyword_weight.unwrap_or(0.25);
    let structural_weight = config.structural_weight.unwrap_or(0.15);
    let terms = extract_query_terms(query);

    let mut results: Vec<SearchResult> = candidates
        .iter()
        .map(|candidate| {
            let (chunk, vector_score) = match candidate {
                Candidate::Hit(hit) => (&hit.chunk, hit.score),
                Candidate::Result(result) => (&result.chunk, result.vector_score),
            };
            let keyword = compute_keyword_score(&chunk.base.content.to_string_lossy(), &terms);
            let structural = compute_structural_score(chunk, &terms);
            SearchResult {
                chunk: chunk.clone(),
                vector_score,
                rerank_score: None,
                final_score: vector_weight * vector_score
                    + keyword_weight * keyword
                    + structural_weight * structural,
                matched_keywords: None,
                match_explanation: None,
            }
        })
        .collect();
    sb_js::sort_by(&mut results, |a, b| b.final_score - a.final_score);
    results
}
