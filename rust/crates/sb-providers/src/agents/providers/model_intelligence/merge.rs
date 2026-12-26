//! How one refresh's two feeds become the registry (`refresh` steps 3 to 6).

use sb_contracts::agents::providers::provider_types::RefreshSource;

use super::Models;
use super::static_catalog::{fill_from_static_catalog, hardcoded_models};
use crate::agents::providers::selection::model_facts::ModelFactsStore;
use crate::agents::providers::selection::model_feeds::{PartialModelInfo, merge_enrichment};

/// Puts what was fetched into `models`. `Cache` changed nothing; every other source is to be
/// persisted.
pub(super) fn merge_feeds(
    models: &mut Models,
    mut fetched: Models,
    enrichment: &hashlink::LinkedHashMap<String, PartialModelInfo>,
    facts: &ModelFactsStore,
) -> RefreshSource {
    if !fetched.is_empty() {
        merge_enrichment(&mut fetched, enrichment);
        fill_from_static_catalog(&mut fetched, facts);
        *models = fetched;
        return RefreshSource::Litellm;
    }
    // models.dev only.
    if !enrichment.is_empty() {
        let mut from_enrichment = Models::new();
        merge_enrichment(&mut from_enrichment, enrichment);
        for (id, model) in from_enrichment {
            if !models.contains_key(&id) {
                models.insert(id, model);
            }
        }
        fill_from_static_catalog(models, facts);
        return RefreshSource::ModelsDev;
    }
    // Both failed: the cached data, and without any the hand-written rows.
    if !models.is_empty() {
        return RefreshSource::Cache;
    }
    *models = hardcoded_models().as_ref().clone();
    RefreshSource::Hardcoded
}
