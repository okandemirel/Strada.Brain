//! Which orchestrator an agent's background task runs on (unit W12-APP2, W10-BOOT2.5).

#![allow(clippy::unwrap_used)]

#[path = "../../../../tests/w10_boot3_support/providers.rs"]
mod providers;

#[path = "../../../../../sb-daemon/tests/agent_core_support/mod.rs"]
mod fakes;

use std::rc::Rc;

use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorOptions};
use sb_orchestrate::agents::multi::agent_manager::AgentOrchestrator;

use super::agent_factories;

fn options(root: &str) -> OrchestratorOptions {
    let providers = providers::providers(root, &["openai"]);
    OrchestratorOptions::new(
        providers.manager.clone(),
        Vec::new(),
        Rc::new(fakes::Chat::default()),
        root,
        providers.health.clone(),
    )
}

#[test]
fn an_agents_task_runs_on_the_orchestrator_made_for_it_and_a_strangers_on_the_roots() {
    let dir = sb_replay::TempDir::new().unwrap();
    let path = dir.path();
    sb_rt::run(async move {
        let root = Orchestrator::new(options(&path)).unwrap();
        let (factory, runner) = agent_factories(root.clone());
        let first = factory(options(&path)).unwrap();
        let second = factory(options(&path)).unwrap();
        let stranger: Rc<dyn AgentOrchestrator> =
            Rc::new(Orchestrator::new(options(&path)).unwrap());

        let [one, two, other] = [&first, &second, &stranger].map(|a| a.engine().unwrap());
        let holders = || [&one, &two, &other, &root].map(Rc::strong_count);
        // The runner's answer holds the orchestrator it runs on, and no other.
        for (agent, chosen) in [(&first, 0), (&second, 1), (&stranger, 3)] {
            let mut expected = holders();
            expected[chosen] += 1;
            let runs_on = runner(agent.clone());
            assert_eq!(holders(), expected, "case {chosen}");
            drop(runs_on);
        }
    })
    .unwrap();
}
