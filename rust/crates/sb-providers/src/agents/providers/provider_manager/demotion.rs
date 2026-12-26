//! A (provider, model) attempt that timed out with no first response, and its recovery: see
//! `UnresponsiveModels`.

use std::rc::Rc;

use sb_contracts::AppError;

use super::ProviderManager;
use crate::agents::providers::fallback_chain::ModelNotice;

impl ProviderManager {
    pub fn record_model_unresponsive(
        &self,
        provider_name: &str,
        model: &str,
    ) -> Result<(), AppError> {
        self.unresponsive.unresponsive(provider_name, model)
    }

    /// Clear a model's unresponsive streak after a successful attempt.
    pub fn record_model_responsive(&self, provider_name: &str, model: &str) {
        self.unresponsive.responsive(provider_name, model);
    }

    /// The two notices every chain built here reports to. A notice returns nothing, so a
    /// failing preference store stays here.
    pub(super) fn model_notices(&self) -> (ModelNotice, ModelNotice) {
        let unresponsive = self.unresponsive.clone();
        let responsive = self.unresponsive.clone();
        (
            Rc::new(move |provider: &str, model: &str| {
                let _ = unresponsive.unresponsive(provider, model);
            }),
            Rc::new(move |provider: &str, model: &str| {
                responsive.responsive(provider, model);
            }),
        )
    }
}
