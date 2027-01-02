//! `src/agents/orchestrator-consensus-auto-default.test.ts`: what each `CONSENSUS_MODE` does on a
//! destructive tool turn. The original silences the logger; here it writes to a temporary file.

#![allow(clippy::unwrap_used)]

mod w7t2_reflection_common;

use std::cell::Cell;
use std::rc::Rc;

use sb_config::config::config_types::ConsensusMode;
use sb_contracts::LocalFuture;
use sb_contracts::agent_core::routing::routing_types::{
    ConsensusResult, ConsensusStrategy, TaskClassification, TaskComplexity, TaskType,
};
use sb_contracts::agents::agent_state::create_initial_state;
use sb_contracts::agents::providers::provider_core_interface::ToolCall;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::routing::confidence_estimator::EstimateContext;
use sb_kernel::agent_core::routing::consensus_manager::{
    ConsensusConfig, ConsensusManager, DEFAULT_CONSENSUS_CONFIG, VerifyParams,
};
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_turn::agents::orchestrator_consensus::Consulting;
use sb_turn::agents::orchestrator_loop_shared::*;
use sb_turn::agents::orchestrator_supervisor_routing::SupervisorRole;
use w7t2_reflection_common::*;

const DESTRUCTIVE_PROMPTS: [&str; 3] = [
    "delete all the build artifacts and force push the cleaned history to origin",
    "remove the whole database and drop every table then rm -rf the data directory",
    "silinmesi gereken tüm dosyaları sil ve git push --force ile gönder",
];

/// The real manager, with `verify` replaced.
struct Spied {
    manager: ConsensusManager,
    verified: Rc<Cell<u32>>,
}

impl Consulting for Spied {
    fn should_consult(
        &self,
        confidence: f64,
        task: TaskClassification,
        available_provider_count: f64,
    ) -> ConsensusStrategy {
        self.manager
            .should_consult(confidence, task, available_provider_count)
    }

    fn verify(self: Rc<Self>, _: VerifyParams) -> LocalFuture<'static, ConsensusResult> {
        self.verified.set(self.verified.get() + 1);
        Box::pin(async {
            ConsensusResult {
                agreed: true,
                strategy: ConsensusStrategy::Review,
                original_provider: "p1".to_owned(),
                review_provider: None,
                reasoning: None,
                usages: None,
                unanswered: None,
            }
        })
    }
}

struct Lowest;

impl Estimating for Lowest {
    fn estimate(&self, _: &EstimateContext<'_>) -> f64 {
        0.05
    }
}

fn call(id: &str, name: &str, key: &str, value: &str) -> ToolCall {
    let input: Object = [(key, Value::from(value))].into_iter().collect();
    ToolCall {
        id: id.to_owned().into(),
        name: name.to_owned().into(),
        input: Value::Object(input),
        provider_metadata: None,
    }
}

fn ctx(mode: ConsensusMode, prompt: &str) -> (ConsensusContext, Rc<Cell<u32>>) {
    let verified = Rc::new(Cell::new(0));
    let manager = ConsensusManager::new(
        ConsensusConfig {
            mode,
            ..DEFAULT_CONSENSUS_CONFIG
        },
        ProviderHealthRegistry::new(Default::default(), Default::default()),
    )
    .unwrap();
    let context = ConsensusContext {
        consensus_manager: Some(Rc::new(Spied {
            manager,
            verified: Rc::clone(&verified),
        })),
        consensus_mode: mode,
        confidence_estimator: Some(Rc::new(Lowest)),
        available_provider_count: Box::new(|| Ok(2.0)),
        task_classifier: Rc::new(TaskClassifier),
        prompt: js(prompt),
        response_text: js("done"),
        tool_calls: vec![call("t1", "shell_exec", "command", "rm -rf build")],
        current_assignment: assignment(SupervisorRole::Executor, "p1", "m1"),
        current_provider_capabilities: None,
        agent_state: create_initial_state(js("task")),
        execution_strategy: strategy(TaskType::Analysis, TaskComplexity::Simple, "p2", "m2"),
        identity_key: "ik".to_owned(),
        chat_id: "c1".to_owned(),
        log_label: None,
        on_usage: None,
        resolve_consensus_review_assignment: Box::new(|_, _, _| {
            Ok(Some(assignment(SupervisorRole::Reviewer, "p2", "m2")))
        }),
        record_execution_trace: Rc::new(|_| {}),
        record_phase_outcome: Rc::new(|_| {}),
    };
    (context, verified)
}

#[test]
fn auto_never_calls_the_reviewer_at_the_lowest_confidence() {
    for prompt in DESTRUCTIVE_PROMPTS {
        run(async move {
            let (context, verified) = ctx(ConsensusMode::Auto, prompt);
            run_consensus_if_available(context).await;
            assert_eq!(verified.get(), 0, "{prompt}");
        });
    }
}

#[test]
fn critical_only_and_always_call_the_reviewer_on_the_same_destructive_tool_turn() {
    for mode in [ConsensusMode::CriticalOnly, ConsensusMode::Always] {
        run(async move {
            let (context, verified) = ctx(mode, DESTRUCTIVE_PROMPTS[0]);
            assert!(!context.tool_calls.is_empty());
            run_consensus_if_available(context).await;
            assert_eq!(verified.get(), 1, "{mode:?}");
        });
    }
}

#[test]
fn a_non_destructive_tool_turn_is_not_reviewed_even_in_always() {
    run(async {
        let (mut context, verified) = ctx(ConsensusMode::Always, "read the readme");
        context.tool_calls = vec![call("t2", "file_read", "path", "README.md")];
        run_consensus_if_available(context).await;
        assert_eq!(verified.get(), 0);
    });
}
