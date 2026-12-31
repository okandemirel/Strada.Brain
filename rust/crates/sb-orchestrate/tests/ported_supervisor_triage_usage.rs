//! `supervisor/supervisor-triage-usage.test.ts`: the real brain, the real capability matcher and
//! the real process ledger; the decomposer, the triage provider and the node executor are seams.

#![allow(clippy::unwrap_used)]

mod sup1_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::supervisor::supervisor_types::WorkerUsageEvent;
use sb_contracts::config::subsystem_config_types::{
    ComplexityThreshold, SupervisorConfig, VerificationMode,
};
use sb_contracts::goals::types::GoalTree;
use sb_contracts::traits::NodeSupervisor;
use sb_goals::goals::decompose::decomposer::DecomposeOptions;
use sb_goals::supervisor::supervisor_types::CapabilityTag as Tag;
use sb_js::JsString;
use sb_orchestrate::supervisor::capability_matcher::CapabilityMatcher;
use sb_orchestrate::supervisor::provider_assigner::{ProviderAssigner, ProviderDescriptor};
use sb_orchestrate::supervisor::supervisor_brain::{
    SupervisorBrain, SupervisorBrainOptions, SupervisorDecomposer,
};
use sb_rt::{Task, start};
use sb_testkit::tests::helpers::usage_ledger_harness::{
    Counted, ScriptedReply, install_usage_ledger_harness, scripted_provider, usage,
};
use sup1_support::{goal_node, goal_tree, ok, run};

const TASK: &str = "Tidy up the product";

/// Two leaf nodes with no keyword signal: both go to triage, in one call.
struct Ambiguous;

impl SupervisorDecomposer for Ambiguous {
    fn should_decompose(&self, _: &JsString) -> bool {
        true
    }

    fn decompose_proactive(
        self: Rc<Self>,
        _: String,
        _: JsString,
        _: DecomposeOptions,
    ) -> Task<Result<GoalTree, AppError>> {
        let tree = goal_tree(
            TASK,
            vec![
                goal_node("root", None, TASK, &[]),
                goal_node(
                    "a",
                    Some("root"),
                    "Make the first thing nicer for the people who use it",
                    &[],
                ),
                goal_node(
                    "b",
                    Some("root"),
                    "Make the second thing nicer for the people who use it",
                    &[],
                ),
            ],
        );
        start(async move { Ok(tree) })
    }
}

#[test]
fn the_triage_calls_tokens_reach_the_on_usage_handed_in_the_context_once_and_the_counters() {
    run(async {
        let harness = install_usage_ledger_harness().unwrap();
        let triage = Rc::new(scripted_provider(
            "groq",
            vec![ScriptedReply::Reply {
                text: r#"[{"capabilities":["reasoning"],"preference":"cost"},{"capabilities":["code-gen"],"preference":"quality"}]"#.into(),
                usage: Some(usage(700.0, 80.0)),
            }],
            false,
        ));
        let worker = ProviderDescriptor {
            name: "worker".to_owned(),
            model: "w".to_owned(),
            scores: vec![
                (Tag::Reasoning, 0.9),
                (Tag::Vision, 0.9),
                (Tag::CodeGen, 0.9),
                (Tag::ToolUse, 0.9),
                (Tag::LongContext, 0.9),
                (Tag::Speed, 0.5),
                (Tag::Cost, 0.4),
                (Tag::Quality, 0.9),
                (Tag::Creative, 0.8),
            ],
        };
        let brain = SupervisorBrain::new(SupervisorBrainOptions {
            config: SupervisorConfig {
                enabled: true,
                complexity_threshold: ComplexityThreshold::Complex,
                max_parallel_nodes: 2.0,
                node_timeout_ms: 5000.0,
                verification_mode: VerificationMode::Disabled,
                verification_budget_pct: 15.0,
                triage_provider: "groq".to_owned(),
                max_failure_budget: 3.0,
                diversity_cap: 0.6,
            },
            decomposer: Rc::new(Ambiguous),
            capability_matcher: Rc::new(CapabilityMatcher::new(Some(triage.clone()))),
            provider_assigner: Rc::new(ProviderAssigner::new(
                vec![worker],
                Rc::new(|_| true),
                None,
            )),
            event_emitter: None,
            verify_node: None,
            goal_storage: None,
        });
        brain.set_execute_node(Rc::new(|node, _, _| start(async move { Ok(ok(&node.id)) })));
        let events: Rc<RefCell<Vec<WorkerUsageEvent>>> = Rc::default();
        let seen = events.clone();
        let mut context = sup1_support::verifier::chat_context();
        context.envelope.on_usage = Some(Rc::new(move |event| {
            seen.borrow_mut().push(event);
            Ok(())
        }));

        let result = brain.execute(TASK.to_owned(), context).await.unwrap();

        assert!(result.is_some_and(|r| r.success));
        assert_eq!(triage.calls().len(), 1);
        let events = events.borrow();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].provider, "groq");
        assert_eq!(events[0].input_tokens, 700.0);
        assert_eq!(events[0].output_tokens, 80.0);
        assert_eq!(
            harness.counted(),
            Counted {
                input: 700.0,
                output: 80.0,
                daily_tokens: 780.0
            }
        );
        harness.uninstall();
    });
}
