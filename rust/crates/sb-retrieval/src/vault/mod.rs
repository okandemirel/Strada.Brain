//! `src/vault/*.ts`.

pub mod canvas_generator;
pub mod chunker;
pub mod discovery;
pub mod embedding_adapter;
pub mod env_helpers;
pub mod error;
pub mod fts_query;
pub mod glob_match;
pub mod hash;
mod node;
pub mod path_policy;
pub mod ppr;
pub mod query_pipeline;
pub mod sqlite_vault_store;
pub mod symbol_summarizer;
pub mod vault_registry;
pub mod watcher;
pub mod write_hook;
