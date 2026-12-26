//! `agents/providers/model-intelligence.ts`: model metadata fetched from the public feeds and
//! the official sources, cached in SQLite, with a hand-written fallback registry.

mod fetch;
mod merge;
mod repository;
mod service;
mod snapshots;
mod static_catalog;

pub use sb_contracts::agents::providers::provider_types::RefreshResult;
pub use service::{
    InitializeModelIntelligenceOptions, ModelIntelligenceService, ModelIntelligenceServiceOptions,
};
pub use static_catalog::hardcoded_models;

#[derive(Clone, Debug, PartialEq)]
pub struct ModelInfo {
    pub id: String,
    pub provider: String,
    pub context_window: f64,
    pub max_output_tokens: f64,
    /// Absent: the price is unknown. 0 means free by rule, never "not stated".
    pub input_price_per_million: Option<f64>,
    pub output_price_per_million: Option<f64>,
    pub supports_vision: bool,
    pub supports_thinking: bool,
    pub supports_tool_calling: bool,
    pub supports_streaming: bool,
    pub last_updated: f64,
}

/// The registry's models by id, in the order they were first set.
pub type Models = hashlink::LinkedHashMap<String, ModelInfo>;
