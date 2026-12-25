//! The narrow embedder the matcher reads, and the adapter from a batch provider.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_js::JsString;
use sb_rt::{Task, start};

#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddingVector {
    pub vector: Vec<f64>,
    pub dimensions: f64,
}

/// What a call of `embed` settles with.
pub type Embedded = Result<EmbeddingVector, AppError>;

/// `EmbedderLike`: the returned task is the promise.
pub trait EmbedderLike {
    fn embed(&self, text: JsString) -> Task<Embedded>;
}

struct FromProvider {
    provider: Rc<dyn IEmbeddingProvider>,
}

impl EmbedderLike for FromProvider {
    fn embed(&self, text: JsString) -> Task<Embedded> {
        let provider = self.provider.clone();
        start(async move {
            let batch = start(async move { provider.embed(vec![text]).await }).await?;
            let vector = batch.embeddings.into_iter().next().unwrap_or_default();
            let dimensions = vector.len() as f64;
            Ok(EmbeddingVector { vector, dimensions })
        })
    }
}

/// Adapts a batch embedding provider to the single-text embedder.
pub fn embedder_from_provider(provider: Rc<dyn IEmbeddingProvider>) -> Rc<dyn EmbedderLike> {
    Rc::new(FromProvider { provider })
}
