//! `learning/matching/pattern-matcher.ts`: errors and requests matched against learned instincts.

mod dedup;
mod embedder;
mod error_match;
mod retrieval;
mod similarity;

use std::rc::Rc;

use sb_contracts::core::event_bus::LearningEvent;
use sb_rt::Emit;

pub use embedder::{EmbedderLike, EmbeddingVector, embedder_from_provider};
pub use error_match::{ERROR_MATCH_FACTOR, ErrorMatchOptions};
pub use retrieval::{ScopeContext, SimilarOptions};
pub use sb_retrieval::rag::vector_math::dense_cosine_similarity as vector_cosine_similarity;
pub use similarity::{
    MAX_EDIT_DISTANCE_CHARS, bounded_levenshtein, combined_similarity, string_similarity,
};

use crate::learning::storage::learning_storage::LearningStorage;

#[derive(Clone, Default)]
pub struct PatternMatcherOptions {
    /// Optional embedder for semantic instinct search.
    pub embedder: Option<Rc<dyn EmbedderLike>>,
    /// Optional event bus for merge event emission.
    pub event_bus: Option<Rc<dyn Emit<LearningEvent>>>,
}

/// `PatternMatcher`. Clones share the storage, the embedder and the bus.
#[derive(Clone)]
pub struct PatternMatcher {
    storage: LearningStorage,
    embedder: Option<Rc<dyn EmbedderLike>>,
    event_bus: Option<Rc<dyn Emit<LearningEvent>>>,
}

impl PatternMatcher {
    pub fn new(storage: LearningStorage, options: PatternMatcherOptions) -> Self {
        PatternMatcher {
            storage,
            embedder: options.embedder,
            event_bus: options.event_bus,
        }
    }
}
