//! `retrieve`, with its two bounded caches.

use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use sb_contracts::memory::memory_interface::{
    MemoryResult, RetrievalMode, RetrievalOptions, RetrievalResult,
};
use sb_js::{JsString, sort_by};

use super::FileMemoryManager;
use super::entry::{content_of, filterable, id_of, typed};
use crate::memory::retrieval_filters::{matches_retrieval_filters, to_retrieval_filters};
use crate::memory::text_index::{TermRecord, cosine_similarity, extract_terms};
use crate::memory::unified::agentdb_retrieval::slice_to;

const DEFAULT_MIN_SCORE: f64 = 0.1;
const DEFAULT_LIMIT: f64 = 5.0;
const TERMS_CACHE_MAX: usize = 2000;
const ENTRY_VECTOR_CACHE_MAX: usize = 2000;

/// A map by content that drops its oldest key when a new one finds it full.
pub(super) struct Bounded<V> {
    values: HashMap<JsString, V>,
    order: VecDeque<JsString>,
}

impl<V> Default for Bounded<V> {
    fn default() -> Self {
        Bounded {
            values: HashMap::new(),
            order: VecDeque::new(),
        }
    }
}

impl<V> Bounded<V> {
    fn get(&self, key: &JsString) -> Option<&V> {
        self.values.get(key)
    }

    fn set(&mut self, key: JsString, value: V, max: usize) {
        if !self.values.contains_key(&key) {
            if self.values.len() >= max
                && let Some(oldest) = self.order.pop_front()
            {
                self.values.remove(&oldest);
            }
            self.order.push_back(key.clone());
        }
        self.values.insert(key, value);
    }
}

#[derive(Default)]
pub(super) struct Caches {
    terms: Bounded<Rc<Vec<String>>>,
    /// A vector with the index version it was computed at: a new version makes it stale.
    vectors: Bounded<(u64, Rc<TermRecord>)>,
}

impl FileMemoryManager {
    fn entry_vector(&self, content: &JsString) -> Rc<TermRecord> {
        let index = self.0.index.borrow();
        let version = index.idf_version();
        let mut caches = self.0.caches.borrow_mut();
        if let Some((at, vector)) = caches.vectors.get(content)
            && *at == version
        {
            return vector.clone();
        }
        let terms = match caches.terms.get(content) {
            Some(terms) => terms.clone(),
            None => {
                let terms = Rc::new(extract_terms(&content.to_string_lossy()));
                caches
                    .terms
                    .set(content.clone(), terms.clone(), TERMS_CACHE_MAX);
                terms
            }
        };
        let vector = Rc::new(index.compute_tfidf_by_length(&terms));
        caches.vectors.set(
            content.clone(),
            (version, vector.clone()),
            ENTRY_VECTOR_CACHE_MAX,
        );
        vector
    }

    pub(super) fn search(&self, options: &RetrievalOptions) -> MemoryResult<Vec<RetrievalResult>> {
        let limit = options.base.limit.unwrap_or(DEFAULT_LIMIT);
        let min_score = options.base.min_score.unwrap_or(DEFAULT_MIN_SCORE);

        let query = match &options.mode {
            RetrievalMode::Text(mode) => Some(&mode.query),
            RetrievalMode::Semantic(mode) => Some(&mode.query),
            RetrievalMode::Hybrid(mode) => Some(&mode.query),
            RetrievalMode::Chat(mode) => mode.query.as_ref(),
            RetrievalMode::Type(_) => None,
        };
        let terms = extract_terms(&query.map(JsString::to_string_lossy).unwrap_or_default());
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let query_vector = self.0.index.borrow().compute_tfidf_by_length(&terms);

        // The one filter layer of every retrieval path.
        let filters = to_retrieval_filters(options);
        let now = sb_rt::date_now();

        let entries = self.0.entries.borrow();
        let mut scored = Vec::new();
        for entry in entries.iter() {
            if !matches_retrieval_filters(&filterable(entry), &filters, Some(now))? {
                continue;
            }
            let vector = self.entry_vector(&content_of(entry));
            let score = cosine_similarity(&query_vector, &vector);
            if score >= min_score {
                scored.push((entry, score));
                self.0
                    .access
                    .borrow_mut()
                    .set(id_of(entry), sb_rt::date_now());
            }
        }

        sort_by(&mut scored, |a, b| b.1 - a.1);
        Ok(slice_to(scored, Some(limit))
            .into_iter()
            .map(|(entry, score)| RetrievalResult {
                entry: typed(entry),
                score,
                match_reason: None,
                matched_terms: None,
            })
            .collect())
    }
}
