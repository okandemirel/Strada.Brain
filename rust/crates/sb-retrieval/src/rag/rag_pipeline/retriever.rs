//! Searching the code index.

use sb_contracts::AppError;
use sb_contracts::rag::types::{SearchOptions, SearchResult};
use sb_js::JsString;
use sb_rt::start;

use super::RAGPipeline;
use crate::rag::error::StoreError;
use crate::rag::file_pattern::{
    FilePatternError, FilePatternFilter, FilterOptions, create_file_pattern_filter,
};
use crate::rag::reranker::{Candidate, rerank_results};

const DEFAULT_TOP_K: f64 = 8.0;
const DEFAULT_MIN_SCORE: f64 = 0.15;
const DEFAULT_CANDIDATE_MULTIPLIER: f64 = 3.0;

/// `Math.max(a, b)`, which keeps a NaN.
pub(crate) fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// `list.slice(0, end)`.
pub(crate) fn head<T>(mut list: Vec<T>, end: f64) -> Vec<T> {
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

impl RAGPipeline {
    pub(super) async fn search_code(
        &self,
        query: &JsString,
        options: SearchOptions,
    ) -> Result<Vec<SearchResult>, AppError> {
        let top_k = options.top_k.unwrap_or(DEFAULT_TOP_K);
        let min_score = options.min_score.unwrap_or(DEFAULT_MIN_SCORE);
        let multiplier = options
            .candidate_multiplier
            .unwrap_or(DEFAULT_CANDIDATE_MULTIPLIER);

        // The query's vector, computed here unless the caller has it.
        let query_vector = match &options.query_embedding {
            Some(vector) => vector.clone(),
            None => {
                let provider = self.0.embedding_provider.clone();
                let texts = vec![query.clone()];
                let result = start(async move { provider.embed(texts).await }).await?;
                result
                    .embeddings
                    .into_iter()
                    .next()
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| AppError::new("Embedding provider returned no query vector"))?
            }
        };

        let store = self.store();
        let in_scope = self.file_scope_filter(Some(&options))?;

        // More candidates than asked for, for the filters and the reranker. A scoped search
        // ranks the whole store.
        let wanted = match in_scope {
            Some(_) => js_max(store.count()?, top_k * multiplier),
            None => top_k * multiplier,
        };
        let candidates = start(async move { store.search(&query_vector, wanted).await }).await?;

        let filtered: Vec<Candidate> = candidates
            .into_iter()
            .filter(|hit| {
                options
                    .kinds
                    .as_ref()
                    .is_none_or(|kinds| kinds.contains(&hit.chunk.kind()))
                    && in_scope
                        .as_ref()
                        .is_none_or(|scope| scope.matches(&hit.chunk.base.file_path))
            })
            .map(Candidate::Hit)
            .collect();

        let reranked = rerank_results(&filtered, &query.to_string_lossy(), None);
        Ok(head(
            reranked
                .into_iter()
                .filter(|r| r.final_score >= min_score)
                .collect(),
            top_k,
        ))
    }

    /// The options' `filePattern` as a predicate over chunk paths. The glob is tried against the
    /// caller's root and every root the index was built from: a run's tools see its lease, while
    /// the chunks carry the paths of the checkout that was walked.
    pub fn file_scope_filter(
        &self,
        options: Option<&SearchOptions>,
    ) -> Result<Option<FilePatternFilter>, AppError> {
        let Some(options) = options else {
            return Ok(None);
        };
        let Some(pattern) = options.file_pattern.as_ref().filter(|p| !p.is_empty()) else {
            return Ok(None);
        };
        let root = options
            .file_pattern_root
            .clone()
            .unwrap_or_else(|| sb_log::runtime_paths::safe_current_working_directory("/"));
        let state = self.0.state.borrow();
        let mut roots = vec![root.as_str()];
        roots.extend(state.indexed_roots.iter().map(String::as_str));
        create_file_pattern_filter(pattern.units(), &roots, FilterOptions::default())
            .map(Some)
            .map_err(|error| match error {
                FilePatternError::Refused(message) => AppError::new(message),
                FilePatternError::Js(error) => AppError::from(StoreError::from(error)),
            })
    }
}
