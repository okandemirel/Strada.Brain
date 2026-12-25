//! `rag/embeddings/*`: the embedding providers, the cache in front of them and the choice of one.

pub mod embedding_cache;
pub mod embedding_cache_codec;
pub mod embedding_resolver;
pub mod hash_embeddings;
pub mod ollama_embeddings;
pub mod openai_embeddings;

mod shared;

use shared::{logged, logger, number_of, numbers, response_json};
