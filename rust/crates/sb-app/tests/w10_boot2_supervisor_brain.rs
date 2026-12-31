//! The two cases of `bootstrap-supervisor.test.ts` that drive `SupervisorBrain`: the real brain,
//! and in the first the real node bridge, over a stand-in worker and decomposer.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_app::core::bootstrap::node_bridge::{
    BridgeOrchestrator, NodeBridgeParams, WorkerRunner, create_supervisor_execute_node_bridge,
};
use sb_contracts::AppError;
use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunResult, WorkerRunStatus};
use sb_contracts::config::subsystem_config_types::{
    ComplexityThreshold, SupervisorConfig, VerificationMode,
};
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_contracts::supervisor::supervisor_types::SupervisorContext;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::traits::NodeSupervisor;
use sb_goals::goals::decompose::decomposer::DecomposeOptions;
use sb_goals::supervisor::supervisor_types::CapabilityTag;
use sb_js::JsString;
use sb_orchestrate::supervisor::capability_matcher::CapabilityMatcher;
use sb_orchestrate::supervisor::provider_assigner::{
    ProviderAssigner, ProviderDescriptor, registry_liveness,
};
use sb_orchestrate::supervisor::supervisor_brain::{
    SupervisorBrain, SupervisorBrainOptions, SupervisorDecomposer,
};
use sb_rt::{AbortController, AbortReason, Task, start};
use sb_tasks::tasks::background_executor::{WorkerRunOutput, WorkerRunParams};

const DESIGN: &str = "DESIGN: states Idle→Patrol→Chase→Attack; transitions on player distance";

struct Host;

impl IOrchestrator for Host {
    fn create_agent_core_port(&self) -> Result<Rc<dyn Any>, AppError> {
        unreachable!()
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn Any>, AppError> {
        unreachable!()
    }
}

struct Orchestrator;

impl BridgeOrchestrator for Orchestrator {
    fn handle(&self) -> Rc<dyn IOrchestrator> {
        Rc::new(Host)
    }
}

/// The worker: keeps what it was asked, and answers the design node with the design.
#[derive(Default)]
struct Worker {
    asked: Rc<RefCell<Vec<WorkerRunParams>>>,
}

impl WorkerRunner for Worker {
    fn run_worker_envelope(
        &self,
        _: Rc<dyn IOrchestrator>,
        params: WorkerRunParams,
    ) -> Task<Result<WorkerRunOutput, AppError>> {
        let design = params.prompt.to_string_lossy().starts_with("design");
        self.asked.borrow_mut().push(params);
        let output = JsString::from(if design { DESIGN } else { "implemented" });
        let answer = WorkerRunOutput {
            output,
            worker_result: Some(WorkerRunResult {
                status: WorkerRunStatus::Completed,
                final_summary: JsString::new(),
                visible_response: JsString::new(),
                provider: "claude".into(),
                model: None,
                catalog_version: String::new(),
                assignment_version: 0.0,
                workspace_id: None,
                touched_files: Vec::new(),
                tool_trace: Vec::new(),
                verification_results: Vec::new(),
                review_findings: Vec::new(),
                artifacts: Vec::new(),
                reason: None,
            }),
        };
        start(async move { Ok(answer) })
    }
}

fn node(id: &str, parent: Option<&str>, task: &str, depends_on: &[&str]) -> GoalNode {
    GoalNode {
        id: id.to_owned(),
        parent_id: parent.map(str::to_owned),
        task: task.into(),
        depends_on: depends_on.iter().map(|d| (*d).to_owned()).collect(),
        depth: if parent.is_some() { 1.0 } else { 0.0 },
        status: GoalStatus::Pending,
        result: None,
        error: None,
        created_at: 0.0,
        updated_at: 0.0,
        started_at: None,
        completed_at: None,
        retry_count: None,
        redecomposition_count: None,
        review_status: None,
        review_iterations: None,
    }
}

fn plan(nodes: Vec<GoalNode>) -> GoalTree {
    let mut held = GoalNodes::default();
    for node in nodes {
        held.set(node.id.clone(), node);
    }
    GoalTree {
        root_id: "root".into(),
        session_id: "s".into(),
        task_description: "Build the enemy".into(),
        nodes: held,
        created_at: 0.0,
        plan_summary: None,
    }
}

/// Always decomposes, into the given plan; `while_planning` runs before the plan arrives.
struct Decomposer {
    plan: GoalTree,
    while_planning: Box<dyn Fn()>,
    planned: Cell<usize>,
}

impl SupervisorDecomposer for Decomposer {
    fn should_decompose(&self, _: &JsString) -> bool {
        true
    }
    fn decompose_proactive(
        self: Rc<Self>,
        _: String,
        _: JsString,
        _: DecomposeOptions,
    ) -> Task<Result<GoalTree, AppError>> {
        self.planned.set(self.planned.get() + 1);
        (self.while_planning)();
        let plan = self.plan.clone();
        start(async move { Ok(plan) })
    }
}

fn brain(decomposer: Rc<Decomposer>) -> SupervisorBrain {
    use CapabilityTag as Tag;
    SupervisorBrain::new(SupervisorBrainOptions {
        config: SupervisorConfig {
            enabled: true,
            complexity_threshold: ComplexityThreshold::Complex,
            max_parallel_nodes: 4.0,
            node_timeout_ms: 5000.0,
            verification_mode: VerificationMode::Disabled,
            verification_budget_pct: 15.0,
            triage_provider: "groq".to_owned(),
            max_failure_budget: 3.0,
            diversity_cap: 0.6,
        },
        decomposer,
        capability_matcher: Rc::new(CapabilityMatcher::new(None)),
        provider_assigner: Rc::new(ProviderAssigner::new(
            vec![ProviderDescriptor {
                name: "claude".to_owned(),
                model: "model-a".to_owned(),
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
            }],
            registry_liveness(None),
            None,
        )),
        event_emitter: None,
        verify_node: None,
        goal_storage: None,
    })
}

fn chat() -> SupervisorContext {
    let mut context = SupervisorContext::default();
    context.envelope.chat_id = "chat-1".to_owned();
    context
}

#[test]
fn hands_a_wave_2_node_what_wave_1_produced_on_the_fresh_decomposition_path() {
    sb_rt::run(async {
        let decomposer = Rc::new(Decomposer {
            plan: plan(vec![
                node("root", None, "Build the enemy", &[]),
                node("s1", Some("root"), "design the enemy state machine", &[]),
                node(
                    "s2",
                    Some("root"),
                    "implement the enemy state machine",
                    &["s1"],
                ),
            ]),
            while_planning: Box::new(|| {}),
            planned: Cell::new(0),
        });
        let worker = Worker::default();
        let asked = worker.asked.clone();
        let brain = brain(decomposer);
        brain.set_execute_node(create_supervisor_execute_node_bridge(NodeBridgeParams {
            background_executor: Rc::new(worker),
            orchestrator: Rc::new(Orchestrator),
            workspace_bus: Some(WorkspaceBus::new(|_| {}, || 0.0)),
            default_channel_type: Some("cli".to_owned()),
        }));

        let result = brain
            .execute("Build the enemy".to_owned(), chat())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.succeeded, 2.0);

        let asked = asked.borrow();
        let wave_2 = asked
            .iter()
            .map(|params| params.prompt.to_string_lossy())
            .find(|prompt| prompt.starts_with("implement the enemy state machine"))
            .unwrap();
        assert!(wave_2.contains("Completed dependencies"), "{wave_2}");
        assert!(wave_2.contains("Idle→Patrol→Chase→Attack"), "{wave_2}");
        // The tree linkage follows the same input: every node names its root.
        for params in asked.iter() {
            assert_eq!(params.goal_context.as_ref().unwrap().root_id, "root");
        }
    })
    .unwrap();
}

#[test]
fn a_run_cancelled_while_its_plan_is_still_being_made_never_publishes_that_plan() {
    sb_rt::run(async {
        let controller = Rc::new(AbortController::new());
        let cancel = controller.clone();
        let decomposer = Rc::new(Decomposer {
            plan: plan(vec![
                node("root", None, "Build the enemy", &[]),
                node("s1", Some("root"), "design the enemy state machine", &[]),
            ]),
            while_planning: Box::new(move || cancel.abort(AbortReason::Aborted)),
            planned: Cell::new(0),
        });
        let worker = Worker::default();
        let asked = worker.asked.clone();
        let brain = brain(decomposer.clone());
        brain.set_execute_node(create_supervisor_execute_node_bridge(NodeBridgeParams {
            background_executor: Rc::new(worker),
            orchestrator: Rc::new(Orchestrator),
            workspace_bus: None,
            default_channel_type: Some("cli".to_owned()),
        }));
        let published: Rc<Cell<usize>> = Rc::default();
        let seen = published.clone();
        let mut context = chat();
        context.signal = Some(controller.signal().clone());
        context.on_goal_decomposed = Some(Rc::new(move |_| {
            seen.set(seen.get() + 1);
            Ok(())
        }));

        let result = brain
            .execute("Build the enemy".to_owned(), context)
            .await
            .unwrap();

        // Premise: the plan was really asked for.
        assert_eq!(decomposer.planned.get(), 1);
        assert_eq!(published.get(), 0);
        assert_eq!(result.map_or(0.0, |result| result.succeeded), 0.0);
        assert!(asked.borrow().is_empty());
    })
    .unwrap();
}
