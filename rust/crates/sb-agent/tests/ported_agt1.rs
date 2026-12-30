//! `orchestrator.test.ts` lines 1-5160, the cases no earlier unit ported by name.

#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::*;
use sb_agent::agents::orchestrator::Orchestrator;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    RoutingPreset, TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::agent_state::create_initial_state;
use sb_js::JsString;
use sb_kernel::agent_core::routing::provider_router::{
    AvailableProvider, ProviderManagerRef, ProviderRouter, ProviderRouterOptions,
};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::SynthesisParams;

/// The original's `providerRouter: {}`: only its presence is asked.
struct NoProviders;

impl ProviderManagerRef for NoProviders {
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(Vec::new())
    }
}

/// does not leak the raw worker draft when supervisor synthesis fails
#[test]
fn does_not_leak_the_raw_worker_draft_when_supervisor_synthesis_fails() {
    let logs = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/agt1.log", logs.path())).unwrap();
    sb_rt::run(async {
        let mock = Scripted::silent();
        let failing = Scripted::new("synth", false, || {
            Err(AppError::new("synthesis unavailable"))
        });
        let mut options = options(
            Rc::new(Providers(mock.clone())),
            Vec::new(),
            Rc::default(),
            "/tmp/test-project",
        );
        options.provider_router = Some(Rc::new(ProviderRouter::new(
            Rc::new(NoProviders),
            RoutingPreset::Balanced,
            ProviderRouterOptions::default(),
        )));
        let orch = Orchestrator::new(options).unwrap();

        let mut strategy = orch
            .fixed_strategy_for_tests(
                "Investigate the freeze",
                "user1",
                "mock",
                None,
                mock.clone(),
            )
            .unwrap();
        strategy.task = TaskClassification {
            r#type: TaskType::Analysis,
            complexity: TaskComplexity::Moderate,
            criticality: TaskCriticality::High,
        };
        strategy.synthesizer.provider_name = "synth".to_owned();
        strategy.synthesizer.provider = failing.clone();
        strategy.uses_multiple_providers = true;

        let visible = orch
            .synthesize_for_tests(SynthesisParams {
                chat_id: "chat-synthesis-fallback".to_owned(),
                identity_key: "user1".to_owned(),
                prompt: JsString::from("Investigate the freeze"),
                draft: JsString::from("Geçmiş bağlamı çıkar\nmemory_search ile ara."),
                agent_state: create_initial_state(JsString::from("Investigate the freeze")),
                strategy,
                system_prompt: JsString::from("Test system prompt"),
                usage_handler: None,
            })
            .await
            .unwrap()
            .to_string_lossy();

        assert!(visible.contains("could not safely synthesize"), "{visible}");
        assert!(!visible.contains("memory_search"), "{visible}");
        assert!(!visible.contains("Geçmiş bağlamı çıkar"), "{visible}");
        // The fallback is the failed synthesizer's, not a synthesis that never ran.
        assert_eq!(failing.asked.borrow().len(), 1);
    })
    .unwrap();
}
