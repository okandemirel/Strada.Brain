//! The manager as each of its callers reads it.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::providers::provider_types::{
    ProviderActiveInfo, ProviderExecutionCandidate,
};

use super::ProviderManager;
use crate::agents::providers::provider_catalog::{ProviderCatalogSource, Refreshing};
use crate::agents::providers::selection::model_chooser::{ModelPick, SeatModel};
use crate::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, PickedProviders,
};
use crate::agents::providers::selection::probe_seats::SeatManager;
use crate::agents::providers::selection::routing_info::SeatModels;
use crate::agents::providers::selection::task_aware_provider::TaskAwareSeats;

type Provider = Result<Option<Rc<dyn IAIProvider>>, AppError>;

impl ProviderManager {
    fn active_info_seen(&self, identity_key: &str) -> Result<Option<ActiveInfo>, AppError> {
        let info = self.get_active_info(identity_key)?;
        Ok(Some(ActiveInfo {
            provider_name: Some(info.provider_name),
            model: Some(info.model),
            selection_mode: Some(info.selection_mode.as_str().to_owned()),
        }))
    }

    fn available_seen(&self) -> Vec<AvailableProvider> {
        self.list_available()
            .into_iter()
            .map(|entry| AvailableProvider {
                name: entry.name,
                default_model: Some(entry.default_model),
            })
            .collect()
    }
}

impl ProviderCatalogSource for ProviderManager {
    fn list_execution_candidates(
        &self,
        identity_key: Option<&str>,
    ) -> Result<Vec<ProviderExecutionCandidate>, AppError> {
        ProviderManager::list_execution_candidates(self, identity_key)
    }

    fn get_active_info(&self, chat_id: &str) -> Option<Result<ProviderActiveInfo, AppError>> {
        Some(ProviderManager::get_active_info(self, chat_id))
    }

    fn refresh_model_catalog(&self) -> Option<Refreshing> {
        Some(ProviderManager::refresh_model_catalog(self))
    }
}

impl PickedProviders for ProviderManager {
    fn get_active_info(&self, identity_key: &str) -> Result<Option<ActiveInfo>, AppError> {
        self.active_info_seen(identity_key)
    }

    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(self.available_seen())
    }

    fn can_build_picked(&self) -> bool {
        true
    }

    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Provider {
        Ok(ProviderManager::build_picked_provider(
            self, pick, baseline, order,
        ))
    }
}

impl SeatModels for ProviderManager {
    fn get_active_info(&self, identity_key: &str) -> Result<Option<ActiveInfo>, AppError> {
        self.active_info_seen(identity_key)
    }

    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(self.available_seen())
    }
}

impl SeatManager for ProviderManager {
    fn available_seats(&self) -> Vec<(String, String)> {
        self.list_available()
            .into_iter()
            .map(|entry| (entry.name, entry.default_model))
            .collect()
    }

    fn allows_provider(&self, name: &str) -> bool {
        ProviderManager::allows_provider(self, name)
    }
}

impl TaskAwareSeats for ProviderManager {
    fn get_provider_by_name(&self, name: &str, model: Option<&str>) -> Option<Provider> {
        Some(Ok(ProviderManager::get_provider_by_name(self, name, model)))
    }

    fn get_primary_provider_by_name(&self, name: &str, model: Option<&str>) -> Option<Provider> {
        Some(Ok(ProviderManager::get_primary_provider_by_name(
            self, name, model,
        )))
    }

    fn build_resilient_provider_with_order(
        &self,
        order: &[String],
        primary_model: Option<&str>,
    ) -> Option<Provider> {
        Some(Ok(ProviderManager::build_resilient_provider_with_order(
            self,
            order,
            primary_model,
        )))
    }

    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Option<Provider> {
        Some(Ok(ProviderManager::build_picked_provider(
            self, pick, baseline, order,
        )))
    }
}
