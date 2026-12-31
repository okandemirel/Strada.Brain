//! `findSimilarInstincts`: instincts whose trigger is like a request or another trigger.

use std::rc::Rc;

use sb_contracts::learning::types::{
    CONFIDENCE_THRESHOLDS, Instinct, MS_PER_DAY, MatchType, PatternMatch, ScopeFilterMode,
};
use sb_js::JsString;
use sb_js::number::{round, to_fixed};
use sb_retrieval::rag::vector_math::dense_cosine_similarity;
use sb_rt::yield_now;

use super::PatternMatcher;
use super::dedup::{Duplicate, collect_duplicates};
use super::similarity::{
    TRIGGER_IN_REQUEST_SIMILARITY, fuzzy_floor_for, phrase_index, request_names_trigger,
    string_similarity, token_cosine, token_set,
};
use crate::host::date_now;
use crate::learning::storage::learning_storage::{
    InstinctFilter, LearningStorageError, ScopeQuery,
};
use crate::text::slice_end;

/// What `import()` of a module that is already loaded takes in Node 26 (RECORD-W4-RET1).
const IMPORT_TICKS: usize = 7;

/// The scope a filtered retrieval happens in.
#[derive(Clone, Debug, PartialEq)]
pub struct ScopeContext {
    pub project_path: String,
    pub scope_filter: ScopeFilterMode,
    /// Whom the retrieval happens for.
    pub user_id: Option<String>,
    pub max_age_days: Option<f64>,
    pub recency_boost: f64,
    pub scope_boost: f64,
    pub current_boot_count: Option<f64>,
    pub current_session_id: Option<String>,
}

#[derive(Clone, Default)]
pub struct SimilarOptions {
    /// Default 0.6.
    pub min_similarity: Option<f64>,
    /// Default 5.
    pub max_results: Option<f64>,
    pub type_filter: Option<String>,
    pub scope: Option<ScopeContext>,
    /// The query is a request: a trigger it names as a phrase matches whatever its length.
    pub query_is_request: bool,
    /// Told how many candidates the store returned, before any was scored.
    pub on_candidates: Option<Rc<dyn Fn(usize)>>,
}

/// The age and project boosts of a scoped retrieval.
fn boosted(mut confidence: f64, scope: &ScopeContext, instinct: &Instinct) -> f64 {
    confidence *= scope.scope_boost;
    let age_days = ((date_now() - instinct.created_at) / MS_PER_DAY)
        .floor()
        .max(0.0);
    let recency = 1.0 - (age_days / 365.0);
    let recency = if recency.is_nan() {
        recency
    } else {
        recency.max(0.5)
    };
    confidence * (scope.recency_boost * recency)
}

fn percent(similarity: f64) -> String {
    to_fixed(similarity * 100.0, 1).unwrap_or_default()
}

fn matched(
    instinct: &Instinct,
    r#type: MatchType,
    confidence: f64,
    similarity: f64,
    reason: String,
    field: &str,
) -> PatternMatch {
    PatternMatch {
        id: instinct.id.as_str().to_owned(),
        r#type,
        confidence,
        relevance: similarity,
        instinct: Some(instinct.clone()),
        error_pattern: None,
        match_reason: reason.into(),
        matched_fields: vec![field.to_owned()],
        priority: round(confidence * 100.0),
    }
}

impl PatternMatcher {
    /// Instincts similar to `trigger_pattern`, best first. The future is `async`: start it.
    pub fn find_similar_instincts(
        &self,
        trigger_pattern: JsString,
        options: SimilarOptions,
    ) -> impl Future<Output = Result<Vec<PatternMatch>, LearningStorageError>> + 'static {
        #[cfg(any(test, feature = "test-hooks"))]
        crate::test_hooks::similar_called(&trigger_pattern, options.scope.as_ref());
        let matcher = self.clone();
        async move { matcher.similar(trigger_pattern, options).await }
    }

    async fn similar(
        self,
        trigger_pattern: JsString,
        options: SimilarOptions,
    ) -> Result<Vec<PatternMatch>, LearningStorageError> {
        let min_similarity = options.min_similarity.unwrap_or(0.6);
        let max_results = options.max_results.unwrap_or(5.0);
        let scope = options.scope;

        // The vectors are read only when the semantic pass will compare them.
        let with_embedding = self.embedder.is_some();
        let mut candidates = match &scope {
            Some(scope) => {
                let mut query = ScopeQuery::new(scope.project_path.clone(), scope.scope_filter);
                query.max_age_days = scope.max_age_days;
                query.user_id = scope.user_id.clone().filter(|u| !u.is_empty());
                query.event_bus = self.event_bus.as_deref();
                query.with_embedding = Some(with_embedding);
                self.storage.get_instincts_for_scope(&query)?
            }
            None => self.storage.get_instincts(&InstinctFilter {
                with_embedding: Some(with_embedding),
                ..Default::default()
            })?,
        };

        if let Some(filter) = options.type_filter.as_deref().filter(|f| !f.is_empty()) {
            candidates.retain(|i| i.r#type.as_str() == filter);
        }
        if let Some(on_candidates) = &options.on_candidates {
            on_candidates(candidates.len());
        }

        let mut matches: Vec<PatternMatch> = Vec::new();
        // Pairs for eager dedup (scope mode only).
        let mut duplicates: Vec<Duplicate> = Vec::new();

        // The query is the whole prompt: tokenize it once, not per candidate.
        let query_tokens = token_set(&trigger_pattern);
        let request_index = options
            .query_is_request
            .then(|| phrase_index(&trigger_pattern));
        // The lowest score anything below is discarded at.
        let score_floor = match scope {
            Some(_) if !min_similarity.is_nan() => {
                min_similarity.min(CONFIDENCE_THRESHOLDS::SIMILAR)
            }
            _ => min_similarity,
        };

        for instinct in &candidates {
            let exact = instinct.trigger_pattern == trigger_pattern;
            let cosine = token_cosine(&token_set(&instinct.trigger_pattern), &query_tokens);
            let floor = fuzzy_floor_for(score_floor, cosine);
            let fuzzy = if exact {
                1.0
            } else if floor > 1.0 {
                0.0
            } else {
                string_similarity(&instinct.trigger_pattern, &trigger_pattern, floor)
            };

            let blended = fuzzy * 0.6 + cosine * 0.4;
            let named = !exact
                && blended < TRIGGER_IN_REQUEST_SIMILARITY
                && request_index
                    .as_deref()
                    .is_some_and(|index| request_names_trigger(index, &instinct.trigger_pattern));
            let similarity = if exact {
                1.0
            } else if named {
                TRIGGER_IN_REQUEST_SIMILARITY
            } else {
                blended
            };
            let mut confidence = similarity * instinct.confidence;
            if let Some(scope) = &scope {
                confidence = boosted(confidence, scope, instinct);
            }

            if similarity >= min_similarity {
                let (r#type, reason) = if exact {
                    (MatchType::Exact, "Exact pattern match".to_owned())
                } else {
                    let r#type = if fuzzy > 0.8 {
                        MatchType::Fuzzy
                    } else {
                        MatchType::Contextual
                    };
                    let reason = if named {
                        "Trigger named in the request".to_owned()
                    } else {
                        format!("Similarity: {}%", percent(similarity))
                    };
                    (r#type, reason)
                };
                matches.push(matched(
                    instinct,
                    r#type,
                    confidence,
                    similarity,
                    reason,
                    "triggerPattern",
                ));
            }

            if scope.is_some() && similarity >= CONFIDENCE_THRESHOLDS::SIMILAR {
                collect_duplicates(&matches, instinct, &mut duplicates);
            }
        }

        if let Some(embedder) = self.embedder.clone() {
            // `await import("../../rag/vector-math.js")`: node's loader settles the import of a
            // loaded module in this many microtasks, and calls under way pass one another here.
            for _ in 0..IMPORT_TICKS {
                yield_now().await;
            }
            // A failure here is not fatal: the lexical results are returned.
            if let Ok(query) = embedder.embed(trigger_pattern).await {
                for instinct in &candidates {
                    if matches
                        .iter()
                        .any(|m| m.instinct.as_ref().is_some_and(|i| i.id == instinct.id))
                    {
                        continue;
                    }
                    let Some(embedding) = instinct.embedding.as_ref().filter(|e| !e.is_empty())
                    else {
                        continue;
                    };
                    if embedding.len() != query.vector.len() {
                        continue;
                    }
                    let similarity = dense_cosine_similarity(&query.vector, embedding);
                    if similarity >= min_similarity {
                        let mut confidence = similarity * instinct.confidence;
                        if let Some(scope) = &scope {
                            confidence = boosted(confidence, scope, instinct);
                        }
                        matches.push(matched(
                            instinct,
                            MatchType::Semantic,
                            confidence,
                            similarity,
                            format!("Semantic similarity: {}%", percent(similarity)),
                            "embedding",
                        ));
                    }
                }
            }
        }

        self.merge_duplicates(duplicates, &mut matches);

        sb_js::sort_by(&mut matches, |a, b| b.confidence - a.confidence);
        matches.truncate(slice_end(max_results, matches.len()));
        Ok(matches)
    }
}
