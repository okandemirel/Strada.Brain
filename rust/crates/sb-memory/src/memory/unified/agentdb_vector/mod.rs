//! `memory/unified/agentdb-vector.ts`: the vectors of the AgentDB store.

mod embedder;
mod index_store;
mod provenance;
mod reembed_job;

pub(crate) use embedder::embed_entry;
pub use embedder::{
    ProvenancedEmbedding, embed_with_provenance, histogram_embedding, is_hash_based_embedding,
};
pub(crate) use index_store::vector_entry_of;
pub use index_store::{
    AgentDbVectorContext, MemoryVectorStore, SearchHit, StoreFuture, TieringParams,
    agent_db_hnsw_config, open_agent_db_hnsw_store, rebuild_hnsw_index, to_vector_entry,
};
pub use provenance::{
    ReEmbedReason, can_enter_index, index_provenance, infer_provenance, needs_re_embedding,
    provider_provenance,
};
pub use reembed_job::{
    HasMarker, InFlightRow, RE_EMBED_BATCH_SIZE, ReEmbedOptions, ReEmbedResult, RowVersion,
    SetMarker, count_entries_needing_re_embedding, is_still_live, re_embed_hash_entries,
    re_embed_reason, row_version,
};
