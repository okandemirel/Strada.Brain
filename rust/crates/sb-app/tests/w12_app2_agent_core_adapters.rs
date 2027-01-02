//! A decision of the daemon's reasoning loop through the three real things it is given: the
//! provider manager, the budget tracker and the trigger registry (unit W12-APP2, F362.3).

#![allow(clippy::unwrap_used)]

#[path = "w10_boot3_support/providers.rs"]
mod support;

#[path = "../../sb-daemon/tests/agent_core_support/mod.rs"]
mod fakes;

use std::rc::Rc;

use fakes::{Chat, Tasks};
use sb_app::core::budget_storage::BudgetDaemonStorage;
use sb_budget::daemon::budget::budget_tracker::BudgetTracker;
use sb_contracts::config::subsystem_config_types::DaemonBudgetConfig;
use sb_contracts::daemon::daemon_events::{DaemonEvent, TriggerFiredEvent};
use sb_contracts::daemon::daemon_types::{TriggerMetadata, TriggerType};
use sb_daemon::agent_core::agent_core::{AgentCore, AgentCoreParts};
use sb_daemon::agent_core::agent_core_types::PartialAgentCoreConfig;
use sb_daemon::agent_core::observation_engine::ObservationEngine;
use sb_daemon::agent_core::observers::trigger_observer::TriggerObserver;
use sb_daemon::agent_core::priority_scorer::PriorityScorer;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::cron_trigger::CronTrigger;
use sb_kernel::agent_core::routing::provider_router::{ProviderRouter, ProviderRouterOptions};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::Bus;

/// One tick after the trigger fired, with `spent` dollars of a one-dollar day already gone:
/// what was sent to a model.
fn tick(spent: f64) -> Vec<String> {
    let dir = sb_replay::TempDir::new().unwrap();
    let root = dir.path();
    let sent: Rc<std::cell::RefCell<Vec<String>>> = Rc::default();
    let seen = sent.clone();
    sb_rt::run(async move {
        let providers = support::providers(&root, &["openai", "deepseek"]);
        let router = Rc::new(ProviderRouter::new(
            providers.manager.clone(),
            sb_contracts::agent_core::routing::routing_types::RoutingPreset::Performance,
            ProviderRouterOptions {
                provider_health: Some(Rc::new(providers.health.clone())),
                ..ProviderRouterOptions::default()
            },
        ));

        let storage = Rc::new(DaemonStorage::new(
            sb_sqlite::Db::spawn().unwrap(),
            format!("{root}/daemon.db"),
        ));
        storage.initialize().unwrap();
        let budget = Rc::new(BudgetTracker::new(
            Rc::new(BudgetDaemonStorage(storage)),
            DaemonBudgetConfig {
                daily_budget_usd: Some(1.0),
                warn_pct: 0.8,
                limit_scope: None,
            },
        ));
        budget.record_cost(spent, None).unwrap();

        let registry = Rc::new(TriggerRegistry::new());
        let metadata = TriggerMetadata {
            name: "nightly-bake".to_owned(),
            description: "Rebake the lightmaps of every level".into(),
            r#type: TriggerType::Cron,
            cooldown_seconds: None,
        };
        registry
            .register(Rc::new(
                CronTrigger::new(metadata, "0 3 * * *", Some("UTC")).unwrap(),
            ))
            .unwrap();

        let bus = Bus::<DaemonEvent>::new(|_| {}, sb_rt::date_now);
        let engine = Rc::new(ObservationEngine::new());
        engine.register(Rc::new(TriggerObserver::new(registry, bus.clone())));
        engine.start();
        bus.emit(&DaemonEvent::DaemonTriggerFired(TriggerFiredEvent {
            trigger_name: "nightly-bake".to_owned(),
            task_id: None,
            timestamp: sb_rt::date_now(),
        }));

        let core = AgentCore::new(AgentCoreParts {
            observation_engine: engine,
            priority_scorer: PriorityScorer::new(None),
            // Never asked: the router and the manager give the provider that is.
            provider: Rc::new(Unasked),
            task_manager: Rc::new(Tasks::default()),
            channel: Rc::new(Chat::default()),
            budget_tracker: budget,
            instinct_retriever: None,
            // The first tick is due at once.
            config: PartialAgentCoreConfig {
                min_reasoning_interval_ms: Some(0.0),
                ..PartialAgentCoreConfig::default()
            },
            provider_router: Some(router),
            provider_manager: Some(providers.manager.clone()),
            health: providers.health.clone(),
        });
        core.tick().await;
        seen.borrow_mut()
            .clone_from(&providers.wire.bodies.borrow());
        Ok::<(), String>(())
    })
    .unwrap()
    .unwrap();
    sent.take()
}

/// The provider the loop falls back on when it was given no routed one.
struct Unasked;

#[async_trait::async_trait(?Send)]
impl sb_contracts::agents::providers::provider_interface::IAIProvider for Unasked {
    fn name(&self) -> String {
        "unasked".to_owned()
    }

    fn capabilities(
        &self,
    ) -> sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities {
        Default::default()
    }

    async fn chat(
        &self,
        _: &sb_js::JsString,
        _: Vec<sb_contracts::agents::providers::provider_core_interface::ConversationMessage>,
        _: Vec<sb_contracts::agents::providers::provider_core_interface::ToolDefinition>,
        _: Option<sb_contracts::agents::providers::provider_interface::ProviderCallOptions>,
    ) -> Result<
        sb_contracts::agents::providers::provider_core_interface::ProviderResponse,
        sb_contracts::AppError,
    > {
        panic!("the default provider was asked")
    }
}

#[test]
fn a_fired_trigger_reaches_a_model_of_the_manager_with_what_the_registry_says_of_it() {
    let sent = tick(0.0);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("nightly-bake"), "{}", sent[0]);
    assert!(
        sent[0].contains("Rebake the lightmaps of every level"),
        "{}",
        sent[0]
    );
}

#[test]
fn a_spent_budget_refuses_the_decision() {
    assert!(tick(2.0).is_empty());
}
