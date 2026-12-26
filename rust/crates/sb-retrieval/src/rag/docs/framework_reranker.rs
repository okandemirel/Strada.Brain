//! `rag/docs/framework-reranker.ts`: the base reranker with a boost by the source of a hit, so
//! that framework documentation ranks over project code.

use sb_contracts::rag::docs::doc_rag_interface::{DOC_SOURCE_PRIORITY, DocSourceType};
use sb_contracts::rag::types::{
    Chunk, ChunkBody, SearchResult, VectorSearchHit, is_documentation_chunk,
};
use sb_js::JsString;

use super::chunk_members::framework_members;
use crate::rag::reranker::{compute_keyword_score, extract_query_terms};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameworkRerankerConfig {
    pub vector_weight: f64,
    pub keyword_weight: f64,
    pub structural_weight: f64,
    pub source_boost_weight: f64,
    pub recency_weight: f64,
}

pub const DEFAULT_FRAMEWORK_RERANKER_CONFIG: FrameworkRerankerConfig = FrameworkRerankerConfig {
    vector_weight: 0.50,
    keyword_weight: 0.20,
    structural_weight: 0.10,
    source_boost_weight: 0.15,
    recency_weight: 0.05,
};

fn compute_source_score(chunk: &Chunk) -> f64 {
    if let Some((_, source)) = framework_members(chunk) {
        let source = DocSourceType::from(source.as_str());
        return DOC_SOURCE_PRIORITY
            .iter()
            .find(|(of, _)| *of == source)
            .map_or(0.5, |(_, priority)| *priority);
    }
    if is_documentation_chunk(chunk) {
        0.45
    } else {
        0.50
    }
}

/// The boost of a documentation chunk whose title or hierarchy names a term.
fn compute_structural_score(chunk: &Chunk, terms: &[String]) -> f64 {
    let mut score = 0.0;
    let doc = match &chunk.body {
        ChunkBody::Doc(doc) => Some(doc),
        ChunkBody::FrameworkDoc(framework) => Some(&framework.doc),
        _ => None,
    };
    if let Some(doc) = doc.filter(|_| is_documentation_chunk(chunk)) {
        let names_a_term = |text: &str| {
            let lower = sb_js::to_lower_case(text);
            terms.iter().any(|t| lower.contains(t.as_str()))
        };
        if let Some(title) = doc.title.as_ref().filter(|t| !t.is_empty())
            && names_a_term(&title.to_string_lossy())
        {
            score += 0.5;
        }
        if let Some(hierarchy) = &doc.hierarchy {
            let joined: Vec<String> = hierarchy.iter().map(JsString::to_string_lossy).collect();
            if names_a_term(&joined.join(" ")) {
                score += 0.3;
            }
        }
    }
    f64::min(score, 1.0)
}

/// The hits weighed again, best `final_score` first. No config is the default one.
pub fn rerank_with_framework_priority(
    query: &str,
    hits: &[VectorSearchHit],
    config: Option<FrameworkRerankerConfig>,
) -> Vec<SearchResult> {
    let config = config.unwrap_or(DEFAULT_FRAMEWORK_RERANKER_CONFIG);
    let terms = extract_query_terms(query);

    let mut results: Vec<SearchResult> = hits
        .iter()
        .map(|hit| {
            let content = hit.chunk.base.content.to_string_lossy();
            let keyword = compute_keyword_score(&content, &terms);
            let source = compute_source_score(&hit.chunk);
            let structural = compute_structural_score(&hit.chunk, &terms);
            let score = config.vector_weight * hit.score
                + config.keyword_weight * keyword
                + config.structural_weight * structural
                + config.source_boost_weight * source
                // Neutral recency.
                + config.recency_weight * 0.5;
            let lower = sb_js::to_lower_case(&content);
            SearchResult {
                chunk: hit.chunk.clone(),
                vector_score: hit.score,
                rerank_score: None,
                // `Math.min` keeps a NaN.
                final_score: if score > 1.0 { 1.0 } else { score },
                matched_keywords: Some(
                    terms
                        .iter()
                        .filter(|t| lower.contains(t.as_str()))
                        .map(|t| JsString::from(t.as_str()))
                        .collect(),
                ),
                match_explanation: None,
            }
        })
        .collect();
    sb_js::sort_by(&mut results, |a, b| b.final_score - a.final_score);
    results
}
