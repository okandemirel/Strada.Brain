//! `SupervisorBrain.execute` when `onGoalDecomposed` fails, against the recorded original.
#![allow(clippy::unwrap_used)]

mod sup1_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::config::subsystem_config_types::{
    ComplexityThreshold, SupervisorConfig, VerificationMode,
};
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::supervisor::supervisor_types::SupervisorContext;
use sb_contracts::traits::NodeSupervisor;
use sb_goals::goals::decompose::decomposer::DecomposeOptions;
use sb_js::JsString;
use sb_js::json::Value;
use sb_orchestrate::supervisor::capability_matcher::CapabilityMatcher;
use sb_orchestrate::supervisor::provider_assigner::{
    ProviderAssigner, ProviderDescriptor, registry_liveness,
};
use sb_orchestrate::supervisor::supervisor_brain::{
    SupervisorBrain, SupervisorBrainOptions, SupervisorDecomposer,
};
use sb_replay::{Case, Outcome, assert_replay, number, object};
use sb_rt::{Task, start};
use sup1_support::*;

struct Planned;

impl SupervisorDecomposer for Planned {
    fn should_decompose(&self, _prompt: &JsString) -> bool {
        true
    }

    fn decompose_proactive(
        self: Rc<Self>,
        _session_id: String,
        _task: JsString,
        _options: DecomposeOptions,
    ) -> Task<Result<GoalTree, AppError>> {
        start(async {
            Ok(flat_tree(&[
                ("root", "Build it", &[]),
                ("s1", "Create the schema", &[]),
                ("s2", "Add the endpoint", &[]),
            ]))
        })
    }
}

/// One recorded run, on the port.
fn run_case(case: &Case) -> Outcome {
    let message = case.input.as_object().unwrap().get("message").unwrap();
    let message = message.as_str().unwrap().to_string_lossy();
    let seen: Rc<RefCell<Option<Value>>> = Rc::default();
    let out = seen.clone();
    run(async move {
        let executed: Rc<RefCell<Vec<String>>> = Rc::default();
        let events = Rc::new(Events(RefCell::default()));
        let brain = SupervisorBrain::new(SupervisorBrainOptions {
            config: config(),
            decomposer: Rc::new(Planned),
            capability_matcher: Rc::new(CapabilityMatcher::new(None)),
            provider_assigner: Rc::new(ProviderAssigner::new(
                Vec::<ProviderDescriptor>::new(),
                registry_liveness(None),
                None,
            )),
            event_emitter: Some(events.clone()),
            verify_node: None,
            goal_storage: None,
        });
        let ran = executed.clone();
        brain.set_execute_node(Rc::new(move |node, _, _| {
            ran.borrow_mut().push(node.node.id.clone());
            let id = node.node.id.clone();
            start(async move { Ok(ok(&id)) })
        }));
        let mut context = SupervisorContext::default();
        context.envelope.chat_id = "chat".into();
        context.on_goal_decomposed = Some(Rc::new(move |_| Err(AppError::new(message.clone()))));
        let result = brain
            .execute("Build it all".into(), context)
            .await
            .unwrap()
            .unwrap();
        let reason = events.all().iter().find_map(|event| match event {
            WorkspaceEvent::SupervisorAborted(aborted) => Some(aborted.reason.clone()),
            _ => None,
        });
        let strings = |items: Vec<&str>| Value::Array(items.into_iter().map(text).collect());
        let executed = executed.borrow();
        *out.borrow_mut() = Some(object([
            (
                "executed",
                strings(executed.iter().map(String::as_str).collect()),
            ),
            ("events", strings(events.names())),
            ("reason", Value::String(reason.unwrap_or_default())),
            (
                "result",
                object([
                    ("success", Value::Bool(result.success)),
                    ("partial", Value::Bool(result.partial)),
                    ("output", Value::String(result.output.clone())),
                    ("totalNodes", number(result.total_nodes)),
                ]),
            ),
        ]));
    });
    Outcome::ok(seen.borrow_mut().take().unwrap())
}

fn text(value: &str) -> Value {
    Value::String(JsString::from(value))
}

fn config() -> SupervisorConfig {
    SupervisorConfig {
        enabled: true,
        complexity_threshold: ComplexityThreshold::Complex,
        max_parallel_nodes: 4.0,
        node_timeout_ms: 5000.0,
        verification_mode: VerificationMode::Disabled,
        verification_budget_pct: 15.0,
        triage_provider: "groq".to_string(),
        max_failure_budget: 3.0,
        diversity_cap: 0.6,
    }
}

#[test]
fn a_goal_root_that_cannot_be_attached_stops_the_run_before_any_step() {
    assert_replay(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-tasks/W8-TSK2/goal-attach.json"),
        run_case,
    );
}
