//! `src/agents/providers/selection/clarification-review-assignment.test.ts`.

#![allow(clippy::unwrap_used)]

mod a_common;

use std::rc::Rc;

use a_common::*;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{TaskCriticality, TaskType};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_providers::agents::providers::fallback_chain::{
    ChainAttemptMeta, FallbackChainOptions, FallbackChainProvider,
};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, PickedProviders};
use sb_turn::agents::orchestrator_supervisor_routing::{
    RoutingProviders, SupervisorRoutingContext, TaskClassifying,
};
use sb_turn::agents::providers::selection::clarification_review_assignment::clarification_review_assignment;

struct Manager(Rc<dyn IAIProvider>);

impl PickedProviders for Manager {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some("alpha".to_owned()),
            model: Some("alpha-large".to_owned()),
            selection_mode: None,
        }))
    }
}

impl RoutingProviders for Manager {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(Rc::clone(&self.0))
    }
}

struct Unused;

impl TaskClassifying for Unused {
    fn classify(
        &self,
        _: &str,
    ) -> sb_contracts::agent_core::routing::routing_types::TaskClassification {
        task(TaskType::Analysis, TaskCriticality::Medium)
    }
}

#[test]
fn is_named_by_the_active_seat_and_model_not_by_the_chain_that_carries_the_call() {
    run(async {
        let health =
            ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
        let chain: Rc<dyn IAIProvider> = Rc::new(
            FallbackChainProvider::new(
                vec![provider("alpha")],
                FallbackChainOptions {
                    attempt_meta: vec![ChainAttemptMeta {
                        provider: "alpha".to_owned(),
                        model: "alpha-large".to_owned(),
                        newcomer: None,
                    }],
                    ..FallbackChainOptions::default()
                },
                &health,
            )
            .unwrap(),
        );
        let ctx = SupervisorRoutingContext {
            provider_manager: Rc::new(Manager(Rc::clone(&chain))),
            provider_router: None,
            model_intelligence: None,
            metrics: None,
            rate_limiter: None,
            task_classifier: Rc::new(Unused),
            health,
        };

        let reviewer = clarification_review_assignment(&ctx, "owner", None).unwrap();

        assert_eq!(chain.name(), "chain(alpha)");
        assert_eq!(reviewer.provider_name, "alpha");
        assert_eq!(reviewer.model_id.as_deref(), Some("alpha-large"));
        assert!(same(&reviewer.provider, &chain));
    });
}
