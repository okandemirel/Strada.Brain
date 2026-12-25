//! The snapshot declarations of `agents/providers/provider-source-registry.ts`.

use crate::str_union::str_union;

str_union!(ProviderSignalKind {
    Command = "command",
    Feature = "feature",
    Model = "model",
});

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderOfficialSignal {
    pub kind: ProviderSignalKind,
    pub title: String,
    pub value: String,
    pub url: String,
    pub source_label: String,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderOfficialSnapshot {
    pub provider: String,
    pub last_updated: f64,
    pub source_urls: Vec<String>,
    pub signals: Vec<ProviderOfficialSignal>,
    pub feature_tags: Vec<String>,
}
