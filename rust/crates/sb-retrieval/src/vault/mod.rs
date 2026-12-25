//! `src/vault/*.ts`.

pub mod canvas_generator;
pub mod chunker;
pub mod dev_knowledge_writer;
pub mod discovery;
pub mod embedding_adapter;
pub mod env_helpers;
pub mod error;
pub mod framework_vault_targets;
pub mod fts_query;
pub mod glob_match;
pub mod hash;
mod node;
pub mod obsidian_client;
pub mod path_policy;
pub mod ppr;
pub mod query_pipeline;
pub mod sqlite_vault_store;
pub mod symbol_summarizer;
pub mod vault_registry;
pub mod watcher;
pub mod write_hook;
