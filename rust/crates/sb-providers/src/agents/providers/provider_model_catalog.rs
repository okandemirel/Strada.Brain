//! The types of `agents/providers/provider-model-catalog.ts` this unit needs.

use sb_contracts::agents::providers::provider_core_interface::ServedModel;

/// `string | ServedModel`.
#[derive(Clone, Debug, PartialEq)]
pub enum LoadedModel {
    Id(String),
    Served(ServedModel),
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoadedProvider {
    pub name: String,
    pub models: Vec<LoadedModel>,
    pub label: Option<String>,
    pub default_model: Option<String>,
}

/// The per-provider model lists fed in by the injected loader.
pub type LoadedProviders = Vec<LoadedProvider>;
