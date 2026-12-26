//! The assignment and strategy types, and what routing needs from the orchestrator.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionRole, ExecutionTraceSource, ProviderRoutingDecision, RoutingDecision,
    TaskClassification,
};
use sb_contracts::agents::providers::provider_core_interface::{
    ProviderCapabilities, ProviderServedBy,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_kernel::agent_core::routing::provider_router::{ProviderRouter, ResolveOptions};
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_knowledge::ModelIntelligenceLookup;
use sb_providers::agents::providers::provider_manager::ProviderManager;
use sb_providers::agents::providers::selection::model_selector::{
    AvailableProvider, PickedProviders, Substitution,
};

use crate::agents::orchestrator_phase_telemetry::TelemetryAssignment;
use crate::agents::orchestrator_supervisor_routing::accounting::{UsageMetrics, UsageRateLimiter};

pub type SupervisorRole = ExecutionRole;

#[derive(Clone)]
pub struct SupervisorAssignment {
    pub role: SupervisorRole,
    pub provider_name: String,
    pub model_id: Option<String>,
    pub provider: Rc<dyn IAIProvider>,
    pub reason: String,
    pub trace_source: Option<ExecutionTraceSource>,
    pub assignment_version: Option<f64>,
    pub catalog_version: Option<String>,
    /// The chain member that served the turn this assignment was used for.
    pub served_by: Option<ProviderServedBy>,
    /// Set when model selection chose this assignment's model in place of another.
    pub substitution: Option<Substitution>,
}

impl SupervisorAssignment {
    pub fn telemetry(&self) -> TelemetryAssignment<'_> {
        TelemetryAssignment {
            provider_name: &self.provider_name,
            model_id: self.model_id.as_deref(),
            role: self.role,
            reason: &self.reason,
            trace_source: self.trace_source,
            served_by: self.served_by.as_ref(),
            provider: Some(self.provider.as_ref()),
        }
    }
}

#[derive(Clone)]
pub struct SupervisorExecutionStrategy {
    pub task: TaskClassification,
    pub planner: SupervisorAssignment,
    pub executor: SupervisorAssignment,
    pub reviewer: SupervisorAssignment,
    pub synthesizer: SupervisorAssignment,
    pub uses_multiple_providers: bool,
    /// Every role is bound to one provider that must serve the turn alone.
    pub provider_pinned: bool,
}

/// What routing asks of the provider manager. A method the manager does not have answers as
/// the default does.
pub trait RoutingProviders: PickedProviders {
    fn get_provider(&self, identity_key: &str) -> Result<Rc<dyn IAIProvider>, AppError>;

    fn get_provider_by_name(
        &self,
        _name: &str,
        _model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(None)
    }

    fn get_primary_provider_by_name(
        &self,
        _name: &str,
        _model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(None)
    }

    fn get_routing_metadata(
        &self,
        _name: &str,
        _model: Option<&str>,
        _identity_key: &str,
    ) -> Result<Option<ProviderRoutingDecision>, AppError> {
        Ok(None)
    }

    fn list_execution_candidates(
        &self,
        _identity_key: &str,
    ) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(Vec::new())
    }

    /// `listRoutable?.()`: `None` when the manager has none.
    fn list_routable(&self) -> Result<Option<Vec<AvailableProvider>>, AppError> {
        Ok(None)
    }

    fn get_provider_capabilities(
        &self,
        _name: &str,
        _model: Option<&str>,
    ) -> Result<Option<ProviderCapabilities>, AppError> {
        Ok(None)
    }
}

fn available(name: String, default_model: String) -> AvailableProvider {
    AvailableProvider {
        name,
        default_model: Some(default_model),
    }
}

impl RoutingProviders for ProviderManager {
    fn get_provider(&self, identity_key: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        ProviderManager::get_provider(self, identity_key)
    }

    fn get_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(ProviderManager::get_provider_by_name(self, name, model))
    }

    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(ProviderManager::get_primary_provider_by_name(
            self, name, model,
        ))
    }

    fn get_routing_metadata(
        &self,
        name: &str,
        model: Option<&str>,
        identity_key: &str,
    ) -> Result<Option<ProviderRoutingDecision>, AppError> {
        ProviderManager::get_routing_metadata(self, name, model, Some(identity_key)).map(Some)
    }

    fn list_execution_candidates(
        &self,
        identity_key: &str,
    ) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(
            ProviderManager::list_execution_candidates(self, Some(identity_key))?
                .into_iter()
                .map(|c| available(c.name, c.default_model))
                .collect(),
        )
    }

    fn list_routable(&self) -> Result<Option<Vec<AvailableProvider>>, AppError> {
        Ok(Some(
            ProviderManager::list_routable(self)
                .into_iter()
                .map(|c| available(c.name, c.default_model))
                .collect(),
        ))
    }

    fn get_provider_capabilities(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Result<Option<ProviderCapabilities>, AppError> {
        Ok(ProviderManager::get_provider_capabilities(
            self, name, model,
        ))
    }
}

/// The router's pick.
#[derive(Clone, Debug)]
pub struct RoutedProvider {
    pub provider: String,
    pub reason: String,
    pub model: Option<String>,
    pub assignment_version: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
pub struct RoutingRequest<'a> {
    pub identity_key: &'a str,
    pub task_description: Option<&'a str>,
    pub project_world_fingerprint: Option<&'a str>,
}

pub trait ProviderRouting {
    fn resolve(
        &self,
        task: TaskClassification,
        phase: Option<&str>,
        request: RoutingRequest<'_>,
    ) -> Result<RoutedProvider, AppError>;

    /// `resolveWithCatalog?`: `None` when the router has none.
    fn resolve_with_catalog(
        &self,
        _task: TaskClassification,
        _phase: Option<&str>,
        _request: RoutingRequest<'_>,
    ) -> Option<Result<RoutedProvider, AppError>> {
        None
    }

    /// `recordDecision?`.
    fn record_decision(&self, _decision: RoutingDecision) -> Result<(), AppError> {
        Ok(())
    }
}

fn options<'a>(request: RoutingRequest<'a>) -> ResolveOptions<'a> {
    ResolveOptions {
        identity_key: Some(request.identity_key),
        task_description: request.task_description,
        project_world_fingerprint: request.project_world_fingerprint,
    }
}

impl ProviderRouting for ProviderRouter {
    fn resolve(
        &self,
        task: TaskClassification,
        phase: Option<&str>,
        request: RoutingRequest<'_>,
    ) -> Result<RoutedProvider, AppError> {
        let decision = ProviderRouter::resolve(self, task, phase, &options(request))?;
        Ok(RoutedProvider {
            provider: decision.provider,
            reason: decision.reason,
            model: decision.model,
            assignment_version: None,
        })
    }

    fn resolve_with_catalog(
        &self,
        task: TaskClassification,
        phase: Option<&str>,
        request: RoutingRequest<'_>,
    ) -> Option<Result<RoutedProvider, AppError>> {
        let routed = ProviderRouter::resolve_with_catalog(self, task, phase, &options(request));
        Some(routed.map(|decision| RoutedProvider {
            provider: decision.provider,
            reason: decision.reason,
            model: Some(decision.model),
            assignment_version: Some(decision.assignment_version),
        }))
    }

    fn record_decision(&self, decision: RoutingDecision) -> Result<(), AppError> {
        ProviderRouter::record_decision(self, decision);
        Ok(())
    }
}

pub trait TaskClassifying {
    fn classify(&self, prompt: &str) -> TaskClassification;
}

impl TaskClassifying for TaskClassifier {
    fn classify(&self, prompt: &str) -> TaskClassification {
        TaskClassifier::classify(self, prompt)
    }
}

/// The orchestrator's fields the routing functions read.
#[derive(Clone)]
pub struct SupervisorRoutingContext {
    pub provider_manager: Rc<dyn RoutingProviders>,
    pub provider_router: Option<Rc<dyn ProviderRouting>>,
    pub model_intelligence: Option<Rc<dyn ModelIntelligenceLookup>>,
    pub metrics: Option<Rc<dyn UsageMetrics>>,
    pub rate_limiter: Option<Rc<dyn UsageRateLimiter>>,
    pub task_classifier: Rc<dyn TaskClassifying>,
    /// `ProviderHealthRegistry.getInstance()`.
    pub health: ProviderHealthRegistry,
}
