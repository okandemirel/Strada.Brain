//! The supervisor node bridge reads a trace row's call id as `t.toolCallId?.trim() || `trace-${i}``.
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
use sb_js::json::Value;
use sb_rt::{AbortController, Task, start};
use sb_tasks::tasks::background_executor::{WorkerRunOutput, WorkerRunParams};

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

#[test]
fn a_call_id_is_trimmed_replaced_or_refused() {
    sb_rt::run(async {
        let row = |id: Option<Value>| WorkerToolTrace {
            tool_name: "unity_playthrough".to_owned(),
            tool_call_id: id,
            success: true,
            summary: "done".into(),
            timestamp: 0.0,
            workspace_id: None,
            args: None,
        };
        for (id, read) in [
            (Some(Value::from(" tc-1 ")), "tc-1"),
            (Some(Value::Null), "trace-0"),
            (Some(Value::Undefined), "trace-0"),
            (None, "trace-0"),
        ] {
            let result = run_node("Run it.", row(id)).await;
            assert_eq!(result.tool_results[0].tool_call_id, Value::from(read));
        }
        let result = run_node("Run it.", row(Some(Value::Number(7.0)))).await;
        assert_eq!(result.status, NodeStatus::Failed);
        let output = result.output.to_string_lossy();
        assert!(
            output.contains("t.toolCallId?.trim is not a function"),
            "{output}"
        );
    })
    .unwrap();
}
