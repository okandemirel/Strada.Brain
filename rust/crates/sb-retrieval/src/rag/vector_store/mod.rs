//! `rag/vector-store.ts`: the store of `chunks.json` and `vectors.bin`, searched by scanning
//! every vector.

mod flat_store;
mod flush_scheduler;
mod simmath;
mod store_files;

pub use flat_store::FileVectorStore;
