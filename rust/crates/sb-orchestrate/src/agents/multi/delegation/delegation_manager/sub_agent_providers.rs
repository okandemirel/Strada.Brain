//! The sub-agent's provider manager: its own, with `choosesModels: false`, because what a
//! sub-agent runs was decided above its orchestrator.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::ProviderRoutingDecision;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_providers::agents::providers::provider_manager::ProviderManager;
use sb_providers::agents::providers::selection::model_chooser::{ModelPick, SeatModel};
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, PickedProviders,
};
use sb_providers::agents::providers::selection::task_aware_provider::TaskAwareSeats;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;

pub(super) struct SubAgentProviders(pub Rc<ProviderManager>);

impl PickedProviders for SubAgentProviders {
    fn chooses_models(&self) -> Option<bool> {
        Some(false)
    }
    fn get_active_info(&self, identity_key: &str) -> Result<Option<ActiveInfo>, AppError> {
        PickedProviders::get_active_info(&*self.0, identity_key)
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        PickedProviders::list_available(&*self.0)
    }
    fn can_build_picked(&self) -> bool {
        PickedProviders::can_build_picked(&*self.0)
    }
    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        PickedProviders::build_picked_provider(&*self.0, pick, baseline, order)
    }
}

impl RoutingProviders for SubAgentProviders {
    fn get_provider(&self, identity_key: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        RoutingProviders::get_provider(&*self.0, identity_key)
    }
    fn get_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        RoutingProviders::get_provider_by_name(&*self.0, name, model)
    }
    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        RoutingProviders::get_primary_provider_by_name(&*self.0, name, model)
    }
    fn get_routing_metadata(
        &self,
        name: &str,
        model: Option<&str>,
        identity_key: &str,
    ) -> Result<Option<ProviderRoutingDecision>, AppError> {
        RoutingProviders::get_routing_metadata(&*self.0, name, model, identity_key)
    }
    fn list_execution_candidates(
        &self,
        identity_key: &str,
    ) -> Result<Vec<AvailableProvider>, AppError> {
        RoutingProviders::list_execution_candidates(&*self.0, identity_key)
    }
    fn list_routable(&self) -> Result<Option<Vec<AvailableProvider>>, AppError> {
        RoutingProviders::list_routable(&*self.0)
    }
    fn get_provider_capabilities(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<ProviderCapabilities>, AppError> {
        RoutingProviders::get_provider_capabilities(&*self.0, name, model)
    }
}

impl EngineProviderManager for SubAgentProviders {
    fn get_catalog_snapshot(&self, identity_key: &str) -> Result<Option<f64>, AppError> {
        EngineProviderManager::get_catalog_snapshot(&*self.0, identity_key)
    }
    fn task_aware_seats(&self) -> &dyn TaskAwareSeats {
        self.0.task_aware_seats()
    }
}
