//! `rag/embeddings/*`: the embedding providers, the cache in front of them and the choice of one.
//!
//! OpenAI and the hosts that speak its `/embeddings` take batches of 100 unless the preset says
//! otherwise; Ollama takes a batch or, where that fails, one text a request. The cache is an LRU
//! of 10,000 entries unless told otherwise, keyed by the SHA-256 of provider and text, written to
//! `embedding-cache.bin` at shutdown; the `embedding-cache.json` of before is read once.

pub mod embedding_cache;
pub mod embedding_cache_codec;
pub mod embedding_resolver;
pub mod hash_embeddings;
pub mod ollama_embeddings;
pub mod openai_embeddings;

mod shared;

use shared::{batch_of, cannot_read, logged, logger, number_of, numbers, reply, response_json};
