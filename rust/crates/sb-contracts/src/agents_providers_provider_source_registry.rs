//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct ProviderOfficialSnapshot {
    pub provider: String,
    pub last_updated: f64,
    pub source_urls: Vec<String>,
    pub signals: Vec<crate::agents_providers_provider_source_registry::ProviderOfficialSignal>,
    pub feature_tags: Vec<String>,
}

#[derive(Clone)]
pub enum ProviderOfficialSignalKind {
    Model,
    Command,
    Feature,
}

#[derive(Clone)]
pub struct ProviderOfficialSignal {
    pub kind: crate::agents_providers_provider_source_registry::ProviderOfficialSignalKind,
    pub title: String,
    pub value: String,
    pub url: String,
    pub source_label: String,
    pub tags: Vec<String>,
}
