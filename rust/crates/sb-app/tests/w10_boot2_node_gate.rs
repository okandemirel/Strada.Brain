//! The supervisor node gate over what the run's trace shows: the arguments a call was made
//! with (`v2-agent-runner.integration.test.ts`) and a refusal of the leased Editor bridge
//! (`strada-mcp-lease-bridge.test.ts`).

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use sb_agent::agents::orchestrator::Offer;
use sb_app::core::bootstrap::node_bridge::{
    BridgeOrchestrator, NodeBridgeParams, WorkerRunner, create_supervisor_execute_node_bridge,
};
use sb_contracts::AppError;
use sb_contracts::agents::supervisor::supervisor_types::{
    WorkerExecutionEnvelope, WorkerRunResult, WorkerRunStatus, WorkerToolTrace,
};
use sb_contracts::goals::types::{GoalNode, GoalStatus};
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus, SupervisorContext};
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, Preference, TaggedGoalNode,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_nodehost::core::strada_mcp_lease_bridge::{
    LeaseDeclaration, LeasedBridgeRuling, rule_on_leased_bridge_call,
};
use sb_rt::{AbortController, Task, start};
use sb_tasks::tasks::background_executor::{WorkerRunOutput, WorkerRunParams};
use sb_turn::agents::tool_args_record::record_tool_args;

struct Host;

impl IOrchestrator for Host {
    fn create_agent_core_port(&self) -> Result<Rc<dyn Any>, AppError> {
        unreachable!()
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn Any>, AppError> {
        unreachable!()
    }
}

/// Every tool is offered.
struct Offering;

impl BridgeOrchestrator for Offering {
    fn handle(&self) -> Rc<dyn IOrchestrator> {
        Rc::new(Host)
    }
    fn tool_offered_now(&self, _: &str) -> Offer {
        Offer {
            offered: true,
            reason: None,
        }
    }
    fn offered_tool_names(&self) -> Vec<String> {
        Vec::new()
    }
}

/// What a scripted worker does with its request and answers.
type Script = Rc<dyn Fn(&WorkerRunParams) -> Result<WorkerRunOutput, AppError>>;

struct Runner {
    script: Script,
    seen: Rc<RefCell<Vec<WorkerRunParams>>>,
}

impl WorkerRunner for Runner {
    fn run_worker_envelope(
        &self,
        _: Rc<dyn IOrchestrator>,
        params: WorkerRunParams,
    ) -> Task<Result<WorkerRunOutput, AppError>> {
        let answered = (self.script)(&params);
        self.seen.borrow_mut().push(params);
        start(async move { answered })
    }
}

fn answers(output: &str, result: Option<WorkerRunResult>) -> Script {
    let output = JsString::from(output);
    Rc::new(move |_| {
        Ok(WorkerRunOutput {
            output: output.clone(),
            worker_result: result.clone(),
        })
    })
}

fn goal_node(id: &str, task: &str, depends_on: &[&str]) -> GoalNode {
    GoalNode {
        id: id.to_owned(),
        parent_id: None,
        task: task.into(),
        depends_on: depends_on.iter().map(|d| (*d).to_owned()).collect(),
        depth: 1.0,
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

fn tagged(id: &str, task: &str, depends_on: &[&str]) -> TaggedGoalNode {
    TaggedGoalNode {
        node: goal_node(id, task, depends_on),
        capability_profile: CapabilityProfile {
            primary: Vec::new(),
            preference: Preference::Quality,
            confidence: 1.0,
            source: CapabilitySource::Heuristic,
        },
        time_budget_notice: None,
        assigned_provider: Some("p".into()),
        assigned_model: Some("m".into()),
    }
}

fn context() -> SupervisorContext {
    SupervisorContext {
        envelope: WorkerExecutionEnvelope {
            chat_id: "chat-1".into(),
            task_run_id: Some("taskrun_parent".into()),
            ..WorkerExecutionEnvelope::default()
        },
        ..SupervisorContext::default()
    }
}

/// The node's verdict when the worker's run shows `trace`.
async fn run_node(task: &str, trace: WorkerToolTrace) -> NodeResult {
    let result = WorkerRunResult {
        status: WorkerRunStatus::Completed,
        final_summary: JsString::new(),
        visible_response: JsString::new(),
        provider: "claude".into(),
        model: None,
        catalog_version: String::new(),
        assignment_version: 0.0,
        workspace_id: None,
        touched_files: Vec::new(),
        tool_trace: vec![trace],
        verification_results: Vec::new(),
        review_findings: Vec::new(),
        artifacts: Vec::new(),
        reason: None,
    };
    let node = create_supervisor_execute_node_bridge(NodeBridgeParams {
        background_executor: Rc::new(Runner {
            script: answers("Ran it and reported.", Some(result)),
            seen: Rc::default(),
        }),
        orchestrator: Rc::new(Offering),
        workspace_bus: None,
        default_channel_type: Some("cli".into()),
    });
    node(
        tagged("node-1", task, &[]),
        context(),
        AbortController::new().signal().clone(),
    )
    .await
    .unwrap()
}

/// A successful call, its arguments recorded as the engine records them.
fn called(tool: &str, input: &[(&str, &str)]) -> WorkerToolTrace {
    let mut given = Object::new();
    for (name, value) in input {
        given.insert(*name, Value::from(*value));
    }
    let input = Value::Object(given);
    WorkerToolTrace {
        tool_name: tool.to_owned(),
        tool_call_id: Some("tc-1".to_owned()),
        success: true,
        summary: "done".into(),
        timestamp: 0.0,
        workspace_id: None,
        args: record_tool_args(Some(&input)).map(|args| JsString::from(args.as_str())),
    }
}

fn run(work: impl Future<Output = ()> + 'static) {
    sb_rt::run(work).unwrap();
}

#[test]
fn accepts_the_call_that_used_the_argument() {
    run(async {
        let result = run_node(
            "Run unity_playthrough with sessions \"1,2\".",
            called("unity_playthrough", &[("sessions", "1,2")]),
        )
        .await;
        let output = result.output.to_string_lossy();
        assert!(!output.contains("REQUIRED EVIDENCE MISSING"), "{output}");
        assert_eq!(result.status, NodeStatus::Ok);
    });
}

#[test]
fn still_rejects_a_call_that_used_a_different_one() {
    run(async {
        let result = run_node(
            "Run unity_playthrough with sessions \"1,2\".",
            called("unity_playthrough", &[("sessions", "3")]),
        )
        .await;
        assert_eq!(result.status, NodeStatus::Failed);
        let output = result.output.to_string_lossy();
        assert!(output.contains("sessions \"1,2\""), "{output}");
    });
}

#[test]
fn keeps_a_declared_value_longer_than_sixty_characters_whole() {
    run(async {
        let scene = "Assets/Scenes/LighthouseKeeper/Chapters/TheLongNightWatch.unity";
        let result = run_node(
            &format!("STRADA-REQUIRED-EVIDENCE: unity_scene_analyze scene=\"{scene}\""),
            called("unity_scene_analyze", &[("scene", scene)]),
        )
        .await;
        assert_eq!(result.status, NodeStatus::Ok);
    });
}

#[test]
fn reads_a_call_with_no_arguments_as_a_call_that_filtered_nothing() {
    run(async {
        let result = run_node(
            "STRADA-REQUIRED-EVIDENCE: unity_test_run unfiltered=\"true\"",
            called("unity_test_run", &[]),
        )
        .await;
        assert_eq!(result.status, NodeStatus::Ok);
    });
}

#[test]
fn does_not_fail_a_node_for_a_tool_it_was_refused_this_way() {
    run(async {
        let declared = LeaseDeclaration {
            requires_bridge: true,
            read_only: false,
            required_bridge_methods: 1,
        };
        let Some(LeasedBridgeRuling::Refuse(refusal)) = rule_on_leased_bridge_call(
            "unity_create_scene",
            declared,
            "/work/lease",
            Some("/work/Harbor"),
            None,
        ) else {
            panic!("the bridge did not refuse the leased call");
        };
        let mut trace = called("unity_create_scene", &[]);
        trace.success = false;
        trace.summary = refusal.as_str().into();
        let result = run_node("Run unity_create_scene for the harbor", trace).await;
        assert_eq!(result.status, NodeStatus::Ok);
        let output = result.output.to_string_lossy();
        assert!(output.contains("EVIDENCE UNAVAILABLE"), "{output}");
    });
}
