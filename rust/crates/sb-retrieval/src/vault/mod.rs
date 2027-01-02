//! `src/vault/*.ts`.

pub mod canvas_generator;
pub mod chunker;
pub mod dev_knowledge_vault;
pub mod dev_knowledge_writer;
pub mod discovery;
pub mod embedding_adapter;
pub mod env_helpers;
pub mod error;
pub mod extractors;
pub mod framework_vault_targets;
pub mod fts_query;
pub mod glob_match;
pub mod hash;
mod node;
pub mod obsidian_client;
pub mod obsidian_vault;
pub mod path_policy;
pub mod ppr;
pub mod query_pipeline;
pub mod self_vault;
pub mod sqlite_vault_store;
pub mod symbol_summarizer;
pub mod unity_project_vault;
mod vault_core;
pub mod vault_registry;
pub mod watcher;
pub mod write_hook;
