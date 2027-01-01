//! `v2-agent-runner.integration.test.ts`, "a required-evidence argument reaches the supervisor's
//! node gate" (left by W7-ENG1): a real worker run calls the tool, and the node gate reads the
//! run's own trace.

use std::cell::Cell;
use std::rc::Rc;

use sb_agent::agents::orchestrator::{Orchestrator, WorkerToolMetadata};
use sb_app::core::bootstrap::node_bridge::{
    BridgeOrchestrator, NodeBridgeParams, create_supervisor_execute_node_bridge,
};
use sb_contracts::AppError;
use sb_contracts::agents::supervisor::supervisor_types::WorkerExecutionEnvelope;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::goals::types::{GoalNode, GoalStatus};
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus, SupervisorContext};
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, Preference, TaggedGoalNode,
};
use sb_js::json::{Object, Value};
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_rt::AbortController;
use sb_tasks::tasks::background_executor::{BackgroundExecutor, BackgroundExecutorOptions};
use sb_testkit::tests::helpers::mock_channel::{
    MockChannelOverrides, create_mock_telegram_channel,
};
use sb_testkit::tests::helpers::mock_provider::create_mock_tool_call;

use super::support::*;

struct Probe {
    name: String,
    runs: Rc<Cell<usize>>,
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Probe {
    fn name(&self) -> String {
        self.name.clone()
    }
    fn description(&self) -> String {
        self.name.clone()
    }
    fn input_schema(&self) -> Object {
        Object::new()
    }
    async fn execute(&self, _: Object, _: ToolContext) -> Result<ToolExecutionResult, AppError> {
        self.runs.set(self.runs.get() + 1);
        Ok(ToolExecutionResult {
            content: js("done"),
            is_error: None,
            metadata: None,
        })
    }
}

impl ITool for Probe {}

fn node(task: &str) -> TaggedGoalNode {
    TaggedGoalNode {
        node: GoalNode {
            id: "node-1".into(),
            parent_id: None,
            task: task.into(),
            depends_on: Vec::new(),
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
        },
        capability_profile: CapabilityProfile {
            primary: Vec::new(),
            preference: Preference::Quality,
            confidence: 1.0,
            source: CapabilitySource::Heuristic,
        },
        time_budget_notice: None,
        assigned_provider: None,
        assigned_model: None,
    }
}

/// `runNode(task, tool, input)`.
async fn run_node(task: &str, tool: &str, input: &[(&str, &str)]) -> NodeResult {
    let project = Project::new();
    let channel = create_mock_telegram_channel(MockChannelOverrides::default());
    let provider = provider();
    let mut given = Object::new();
    for (name, value) in input {
        given.insert(*name, Value::from(*value));
    }
    // Twice: a tool that writes is refused in the planning turn and runs in the next.
    for id in ["tc-1", "tc-2"] {
        provider.queue_response(reply(
            "running it",
            vec![create_mock_tool_call(id, tool, given.clone())],
            Stop::ToolUse,
        ));
    }
    provider.set_default_response(says("Ran it and reported."));
    let runs = Rc::new(Cell::new(0));
    let probe: Rc<dyn ITool> = Rc::new(Probe {
        name: tool.to_owned(),
        runs: runs.clone(),
    });
    let orchestrator: Rc<Orchestrator> = connected(
        &provider,
        &channel,
        &project,
        Setup {
            tools: vec![probe],
            metadata: vec![(
                tool.to_owned(),
                WorkerToolMetadata {
                    read_only: Some(true),
                    control_plane_only: None,
                    requires_bridge: None,
                    available: None,
                    availability_reason: None,
                },
            )],
            ..Setup::default()
        },
    )
    .await;
    let health = ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default());
    let executor = Rc::new(BackgroundExecutor::new(BackgroundExecutorOptions::new(
        BridgeOrchestrator::handle(&orchestrator),
        health,
    )));
    let bridge = create_supervisor_execute_node_bridge(NodeBridgeParams {
        background_executor: Rc::new(executor),
        orchestrator: Rc::new(orchestrator.clone()),
        workspace_bus: None,
        default_channel_type: Some("cli".into()),
    });
    let context = SupervisorContext {
        envelope: WorkerExecutionEnvelope {
            chat_id: "chat-1".into(),
            task_run_id: Some("taskrun_parent".into()),
            ..WorkerExecutionEnvelope::default()
        },
        ..SupervisorContext::default()
    };
    let result = bridge(node(task), context, AbortController::new().signal().clone())
        .await
        .unwrap();
    assert!(runs.get() > 0, "the tool never ran");
    result
}

#[test]
fn accepts_the_call_that_used_the_argument() {
    run(async {
        let result = run_node(
            "Run unity_playthrough with sessions \"1,2\".",
            "unity_playthrough",
            &[("sessions", "1,2")],
        )
        .await;
        let output = result.output.to_string_lossy();
        assert!(!output.contains("REQUIRED EVIDENCE MISSING"), "{output}");
        assert_eq!(result.status, NodeStatus::Ok, "{output}");
    });
}

#[test]
fn still_rejects_a_call_that_used_a_different_one() {
    run(async {
        let result = run_node(
            "Run unity_playthrough with sessions \"1,2\".",
            "unity_playthrough",
            &[("sessions", "3")],
        )
        .await;
        let output = result.output.to_string_lossy();
        assert_eq!(result.status, NodeStatus::Failed, "{output}");
        assert!(output.contains("sessions \"1,2\""), "{output}");
    });
}

#[test]
fn keeps_a_declared_value_longer_than_sixty_characters_whole() {
    run(async {
        let scene = "Assets/Scenes/LighthouseKeeper/Chapters/TheLongNightWatch.unity";
        let result = run_node(
            &format!("STRADA-REQUIRED-EVIDENCE: unity_scene_analyze scene=\"{scene}\""),
            "unity_scene_analyze",
            &[("scene", scene)],
        )
        .await;
        assert_eq!(
            result.status,
            NodeStatus::Ok,
            "{}",
            result.output.to_string_lossy()
        );
    });
}

#[test]
fn reads_a_call_with_no_arguments_as_a_call_that_filtered_nothing() {
    run(async {
        let result = run_node(
            "STRADA-REQUIRED-EVIDENCE: unity_test_run unfiltered=\"true\"",
            "unity_test_run",
            &[],
        )
        .await;
        assert_eq!(
            result.status,
            NodeStatus::Ok,
            "{}",
            result.output.to_string_lossy()
        );
    });
}
