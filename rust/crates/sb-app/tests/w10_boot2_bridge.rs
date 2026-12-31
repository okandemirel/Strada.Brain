//! `createSupervisorExecuteNodeBridge`: the cases of `bootstrap-supervisor.test.ts`.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use sb_agent::agents::orchestrator::Offer;
use sb_app::core::bootstrap::node_bridge::{
    BridgeOrchestrator, ExecuteNode, NodeBridgeParams, WorkerRunner,
    create_supervisor_execute_node_bridge,
};
use sb_contracts::AppError;
use sb_contracts::agents::supervisor::supervisor_types::{
    NodeWorkspaces, WorkerExecutionEnvelope, WorkerRunResult, WorkerRunStatus, WorkerToolTrace,
    WorkerUsageEvent, WorkspacePolicy,
};
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus, SupervisorContext};
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::tasks::types::TaskProgressUpdate;
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, Preference, TaggedGoalNode,
};
use sb_js::JsString;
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

#[derive(Default)]
struct Offering {
    hidden: Vec<(&'static str, &'static str)>,
    offered: Vec<&'static str>,
}

impl BridgeOrchestrator for Offering {
    fn handle(&self) -> Rc<dyn IOrchestrator> {
        Rc::new(Host)
    }
    fn tool_offered_now(&self, name: &str) -> Offer {
        let hidden = self.hidden.iter().find(|(hidden, _)| *hidden == name);
        Offer {
            offered: hidden.is_none(),
            reason: hidden.map(|(_, reason)| (*reason).to_owned()),
        }
    }
    fn offered_tool_names(&self) -> Vec<String> {
        self.offered.iter().map(|n| (*n).to_owned()).collect()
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

fn row(tool: &str, success: bool, summary: &str) -> WorkerToolTrace {
    WorkerToolTrace {
        tool_name: tool.to_owned(),
        tool_call_id: None,
        success,
        summary: summary.into(),
        timestamp: 0.0,
        workspace_id: None,
        args: None,
    }
}

fn worker(
    status: WorkerRunStatus,
    reason: Option<&str>,
    trace: Vec<WorkerToolTrace>,
) -> WorkerRunResult {
    WorkerRunResult {
        status,
        final_summary: JsString::new(),
        visible_response: JsString::new(),
        provider: "claude".into(),
        model: None,
        catalog_version: String::new(),
        assignment_version: 0.0,
        workspace_id: None,
        touched_files: Vec::new(),
        tool_trace: trace,
        verification_results: Vec::new(),
        review_findings: Vec::new(),
        artifacts: Vec::new(),
        reason: reason.map(JsString::from),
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

fn completed(output: &str, trace: Vec<WorkerToolTrace>) -> Script {
    answers(
        output,
        Some(worker(WorkerRunStatus::Completed, None, trace)),
    )
}

struct Bridge {
    node: ExecuteNode,
    seen: Rc<RefCell<Vec<WorkerRunParams>>>,
}

fn bridge_with(script: Script, orchestrator: Offering) -> Bridge {
    let seen = Rc::default();
    let node = create_supervisor_execute_node_bridge(NodeBridgeParams {
        background_executor: Rc::new(Runner {
            script,
            seen: Rc::clone(&seen),
        }),
        orchestrator: Rc::new(orchestrator),
        workspace_bus: None,
        default_channel_type: Some("cli".into()),
    });
    Bridge { node, seen }
}

fn bridge(script: Script) -> Bridge {
    bridge_with(script, Offering::default())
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

async fn call(bridge: &Bridge, node: TaggedGoalNode, context: SupervisorContext) -> NodeResult {
    (bridge.node)(node, context, AbortController::new().signal().clone())
        .await
        .unwrap()
}

fn run(work: impl Future<Output = ()> + 'static) {
    sb_rt::run(work).unwrap();
}

fn text(value: &JsString) -> String {
    value.to_string_lossy()
}

#[test]
fn carries_the_workers_tool_evidence_into_node_result_tool_results() {
    run(async {
        let failing = "PlayMode verification FAILED — 3 of 40 tests failed";
        let b = bridge(completed(
            "sprint complete",
            vec![row("unity_playmode_verify", true, failing)],
        ));
        let result = call(&b, tagged("node-1", "Run the suite", &[]), context()).await;
        assert_eq!(result.tool_results.len(), 1);
        assert!(text(&result.tool_results[0].content).contains("3 of 40 tests failed"));
        let metadata = result.tool_results[0].metadata.as_ref().unwrap();
        assert_eq!(
            metadata
                .get("toolName")
                .and_then(|v| v.as_str())
                .map(|s| text(s)),
            Some("unity_playmode_verify".to_owned())
        );
    });
}

#[test]
fn a_node_result_tool_row_keeps_the_providers_real_tool_call_id() {
    run(async {
        let mut first = row("unity_playmode_verify", false, "3 of 40 tests failed");
        first.tool_call_id = Some("toolu_01XYZ".into());
        let b = bridge(completed(
            "done",
            vec![first, row("file_read", true, "read")],
        ));
        let result = call(&b, tagged("node-2", "Run the suite", &[]), context()).await;
        let ids: Vec<_> = result
            .tool_results
            .iter()
            .map(|r| r.tool_call_id.as_str().map(text))
            .collect();
        assert_eq!(
            ids,
            [Some("toolu_01XYZ".to_owned()), Some("trace-1".to_owned())]
        );
    });
}

#[test]
fn tells_the_worker_which_named_tools_this_run_does_not_have_and_what_it_does() {
    run(async {
        let b = bridge_with(
            completed("done", Vec::new()),
            Offering {
                hidden: vec![("unity_create_scene", "the Unity bridge is not connected")],
                offered: vec![
                    "unity_scene_build",
                    "unity_scene_analyze",
                    "file_write",
                    "unity_verify_change",
                ],
            },
        );
        let task = "Run unity_create_scene for the kitchen and verify with unity_verify_change.";
        call(&b, tagged("node-1", task, &[]), context()).await;
        let prompt = text(&b.seen.borrow()[0].prompt);
        assert!(prompt.contains("TOOLS THIS RUN DOES NOT HAVE"));
        assert!(prompt.contains("unity_create_scene: the Unity bridge is not connected"));
        assert!(prompt.contains("unity_scene_build"));
        assert!(prompt.contains("unity_scene_analyze"));
        assert!(!prompt.contains("unity_verify_change: "));
    });
}

#[test]
fn does_not_fail_a_node_for_a_tool_this_run_was_never_offered() {
    run(async {
        let task = "Write the recipe catalogue, then run unity_create_scene for the kitchen.";
        let script = completed(
            "the recipe catalogue is written and compiles",
            vec![row("unity_verify_change", true, "compiled")],
        );
        let hidden = Offering {
            hidden: vec![("unity_create_scene", "the Unity bridge is not connected")],
            offered: Vec::new(),
        };
        let b = bridge_with(script.clone(), hidden);
        let offered = call(&b, tagged("node-1", task, &[]), context()).await;
        assert_eq!(offered.status, NodeStatus::Ok);
        let output = text(&offered.output);
        assert!(output.contains("EVIDENCE UNAVAILABLE — no tool for it in this run"));
        assert!(output.contains("unity_create_scene"));
        assert!(output.contains("NOT done"));

        let b = bridge(script);
        let rejected = call(&b, tagged("node-2", task, &[]), context()).await;
        assert_eq!(rejected.status, NodeStatus::Failed);
        assert!(text(&rejected.output).contains("REQUIRED EVIDENCE MISSING"));
    });
}

#[test]
fn every_node_prompt_carries_the_scope_directive_after_the_task_and_before_the_time_budget() {
    run(async {
        let b = bridge(completed("done", Vec::new()));
        let mut node = tagged(
            "node-3",
            "Run unity_delivery_measure and output the list",
            &[],
        );
        node.time_budget_notice = Some("Time budget: 60 minutes.".into());
        call(&b, node, context()).await;
        let prompt = text(&b.seen.borrow()[0].prompt);
        let task = prompt
            .find("Run unity_delivery_measure and output the list")
            .unwrap();
        let scope = prompt.find("## Scope of this node").unwrap();
        let budget = prompt.find("Time budget: 60 minutes.").unwrap();
        assert!(task < scope && scope < budget);
        assert!(prompt.contains("Do exactly what this node says and nothing else"));
    });
}

#[test]
fn per_node_workspaces_hand_the_node_no_lease() {
    run(async {
        let b = bridge(completed("done", Vec::new()));
        let mut context = context();
        context.envelope.node_workspaces = Some(NodeWorkspaces::PerNode);
        call(&b, tagged("node-1", "Build the board", &[]), context).await;
        let seen = b.seen.borrow();
        assert!(seen[0].workspace_lease.is_none());
        assert!(seen[0].workspace_policy.is_none());
    });
}

#[test]
fn a_completed_node_without_the_tool_evidence_its_task_named_is_failed() {
    run(async {
        let task =
            "Register the driver, then run unity_playthrough and report its verdict VERBATIM.";
        let b = bridge(completed(
            "Driver registered; play-through passes.",
            vec![
                row("unity_verify_change", true, "ok"),
                row("unity_playthrough", false, "PLAY-THROUGH FAILED"),
            ],
        ));
        let result = call(&b, tagged("node-1", task, &[]), context()).await;
        assert_eq!(result.status, NodeStatus::Failed);
        let output = text(&result.output);
        assert!(
            output.contains(
                "REQUIRED EVIDENCE MISSING: the task says run unity_playthrough; 1 run(s), none ok"
            ),
            "{output}"
        );
        assert!(output.contains("Worker report: Driver registered"));

        let b = bridge(completed(
            "done",
            vec![row("unity_playthrough", true, "PLAY-THROUGH OK")],
        ));
        let ok = call(
            &b,
            tagged("node-2", "Then run unity_playthrough and report.", &[]),
            context(),
        )
        .await;
        assert_eq!(ok.status, NodeStatus::Ok);
    });
}

#[test]
fn derives_child_workspace_context_and_remaps_blocked_workers() {
    run(async {
        let b = bridge(answers(
            "Need user input",
            Some(worker(
                WorkerRunStatus::Blocked,
                Some("Need user input"),
                Vec::new(),
            )),
        ));
        let result = call(&b, tagged("node-1", "Inspect screenshot", &[]), context()).await;
        assert_eq!(result.node_id, "node-1");
        assert_eq!(result.status, NodeStatus::Failed);
        assert_eq!(text(&result.output), "Need user input");
        assert_eq!(
            result.blocked_reason.as_ref().map(text),
            Some("Need user input".into())
        );
        let seen = b.seen.borrow();
        let sent = &seen[0];
        assert!(text(&sent.prompt).starts_with("Inspect screenshot\n\n## Scope of this node"));
        assert_eq!(sent.chat_id, "chat-1");
        assert_eq!(sent.channel_type, "cli");
        assert_eq!(sent.task_run_id, "taskrun_parent:node-1");
        assert_eq!(sent.assigned_provider.as_deref(), Some("p"));
    });
}

#[test]
fn stamps_the_parent_goals_monitor_scope_onto_the_worker_envelope() {
    run(async {
        let b = bridge(completed("done", Vec::new()));
        let mut context = context();
        context.envelope.chat_id = "parent-chat".into();
        context.envelope.conversation_id = Some("parent-conversation".into());
        call(&b, tagged("node-9", "Sub-goal A", &[]), context).await;
        let seen = b.seen.borrow();
        assert_eq!(
            seen[0].monitor_scope.as_deref(),
            Some("parent-conversation")
        );
        assert_eq!(seen[0].chat_id, "parent-chat");
        assert_eq!(
            seen[0].conversation_id.as_deref(),
            Some("parent-conversation")
        );
    });
}

#[test]
fn stamps_the_nodes_real_cost_from_the_usage_it_forwarded() {
    fn usage(input: f64, output: f64, cached: Option<f64>) -> WorkerUsageEvent {
        WorkerUsageEvent {
            provider: "claude".into(),
            model: None,
            input_tokens: input,
            output_tokens: output,
            cache_creation_input_tokens: None,
            cache_read_input_tokens: cached,
        }
    }
    fn price(event: &WorkerUsageEvent) -> f64 {
        sb_values::common::cost_model::estimate_cost_with_cache(
            &sb_values::common::cost_model::CacheableTokenUsage {
                input_tokens: event.input_tokens,
                output_tokens: event.output_tokens,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: event.cache_read_input_tokens,
                model: None,
            },
            "claude",
        )
    }
    run(async {
        for failed in [false, true] {
            let (a, b_usage) = (usage(1000.0, 500.0, None), usage(200.0, 100.0, Some(100.0)));
            let (first, second) = (a.clone(), b_usage.clone());
            let status = if failed {
                WorkerRunStatus::Failed
            } else {
                WorkerRunStatus::Completed
            };
            let b = bridge(Rc::new(move |params: &WorkerRunParams| {
                let sink = params.on_usage.clone().unwrap();
                sink(first.clone())?;
                sink(second.clone())?;
                Ok(WorkerRunOutput {
                    output: "boom".into(),
                    worker_result: Some(worker(status, Some("boom"), Vec::new())),
                })
            }));
            let seen: Rc<RefCell<Vec<f64>>> = Rc::default();
            let parent = seen.clone();
            let mut context = context();
            context.envelope.on_usage = Some(Rc::new(move |event| {
                parent.borrow_mut().push(event.input_tokens);
                Ok(())
            }));
            let result = call(&b, tagged("node-3", "Sub-goal C", &[]), context).await;
            let expected = price(&a) + price(&b_usage);
            assert!(expected > 0.0);
            assert!((result.cost - expected).abs() < 1e-10);
            assert_eq!(*seen.borrow(), [1000.0, 200.0]);
        }
    });
}

fn tree(dependency: GoalNode) -> GoalTree {
    let mut nodes = GoalNodes::default();
    nodes.set(dependency.id.clone(), dependency);
    GoalTree {
        root_id: "root".into(),
        session_id: "s".into(),
        task_description: "Build".into(),
        nodes,
        created_at: 0.0,
        plan_summary: None,
    }
}

fn done(id: &str, task: &str, result: &str) -> GoalNode {
    let mut node = goal_node(id, task, &[]);
    node.status = GoalStatus::Completed;
    node.result = Some(result.into());
    node
}

#[test]
fn hands_a_node_what_its_completed_dependency_produced_and_demands_nothing_of_it_for_that() {
    run(async {
        let dependency = done(
            "node-a",
            "Run unity_scene_build to assemble the lighthouse scene",
            "Created it via unity_scene_build. Checked with unity_create_scene too.",
        );
        let b = bridge_with(
            completed("The button is wired.", Vec::new()),
            Offering {
                hidden: vec![("unity_create_scene", "bridge not connected")],
                offered: vec!["unity_scene_build"],
            },
        );
        let mut context = context();
        context.goal_tree = Some(tree(dependency));
        let result = call(
            &b,
            tagged("node-b", "Wire the start button", &["node-a"]),
            context,
        )
        .await;
        let sent = &b.seen.borrow()[0];
        let prompt = text(&sent.prompt);
        assert!(prompt.contains("Completed dependencies"));
        assert!(prompt.contains("Created it via unity_scene_build."));
        assert!(!prompt.contains("TOOLS THIS RUN DOES NOT HAVE"));
        assert_eq!(result.status, NodeStatus::Ok);
        assert_eq!(
            sent.goal_context.as_ref().map(|g| g.root_id.as_str()),
            Some("root")
        );
    });
}

#[test]
fn carries_the_tasks_workspace_policy_none_to_every_node() {
    run(async {
        let b = bridge(completed("done", Vec::new()));
        let mut with = context();
        with.envelope.workspace_policy = Some(WorkspacePolicy::None);
        call(&b, tagged("node-1", "Fix TollgateSettings.cs", &[]), with).await;
        call(&b, tagged("node-2", "Sub-goal", &[]), context()).await;
        let seen = b.seen.borrow();
        assert!(seen[0].workspace_policy.is_some());
        assert!(seen[1].workspace_policy.is_none());
    });
}

#[test]
fn every_worker_event_re_arms_the_parent_tasks_liveness() {
    run(async {
        let b = bridge(Rc::new(|params: &WorkerRunParams| {
            for _ in 0..3 {
                (params.on_progress)(TaskProgressUpdate::Text("unity_generate_sprite".into()));
            }
            Ok(WorkerRunOutput::default())
        }));
        let count = Rc::new(std::cell::Cell::new(0));
        let mut context = context();
        let counted = count.clone();
        context.on_liveness = Some(Rc::new(move || counted.set(counted.get() + 1)));
        call(&b, tagged("node-1", "Generate sprites", &[]), context).await;
        assert_eq!(count.get(), 3);
    });
}

#[test]
fn the_node_bridge_carries_how_the_workers_run_ended() {
    run(async {
        let key = |r: &NodeResult| r.terminal_key.map(|k| k.as_str());
        let go = |script: Script| async move {
            let b = bridge(script);
            call(&b, tagged("node-1", "Build the board", &[]), context()).await
        };
        let ran = |status, reason: &str, output: &str| {
            answers(output, Some(worker(status, Some(reason), Vec::new())))
        };
        use WorkerRunStatus::{Blocked, Completed, Failed};
        let stuck = go(ran(Completed, "verdict-stop:loop-detected", "I got stuck")).await;
        assert_eq!(
            (stuck.status, key(&stuck)),
            (NodeStatus::Ok, Some("task_stuck"))
        );
        assert_eq!(
            key(&go(ran(Completed, "end_turn", "done")).await),
            Some("done")
        );
        assert_eq!(key(&go(answers("some text", None)).await), None);
        let asked = go(ran(Blocked, "blocked:ask_user", "")).await;
        assert_eq!(
            (asked.status, key(&asked)),
            (NodeStatus::Failed, Some("provider_ask_user"))
        );
        assert_eq!(
            key(&go(ran(Failed, "hard-timeout:task", "")).await),
            Some("cut_short")
        );
        let question = go(ran(Blocked, "blocked:question", "Seeds or seasons?")).await;
        for said in [
            question.blocked_reason.clone().unwrap(),
            question.output.clone(),
        ] {
            assert_eq!(text(&said), "blocked:question — Seeds or seasons?");
        }
        let rejected = {
            let b = bridge(ran(Completed, "end_turn", "Driver registered."));
            let task = "Register the driver, then run unity_playthrough and report its verdict.";
            call(&b, tagged("node-1", task, &[]), context()).await
        };
        assert_eq!(
            (rejected.status, key(&rejected)),
            (NodeStatus::Failed, Some("done"))
        );
        let thrown = go(Rc::new(|_| {
            Err(AppError::new("worktree add failed: index.lock exists"))
        }))
        .await;
        assert_eq!(
            (thrown.status, key(&thrown)),
            (NodeStatus::Failed, Some("error"))
        );
        assert_eq!(thrown.infrastructure_fault, Some(true));
        let own = go(ran(Failed, "terminal-failure", "")).await;
        assert_eq!(
            (key(&own), own.infrastructure_fault),
            (Some("task_stuck"), None)
        );
    });
}

#[test]
fn a_stopped_step_says_what_its_worker_said() {
    run(async {
        let question =
            "A lighthouse scene already exists. Should I overwrite it or add a second one?";
        let report = "I could not build it: the tile prefab is missing.";
        let go = |status, reason: &str, output: &str| {
            let b = bridge(answers(
                output,
                Some(worker(status, Some(reason), Vec::new())),
            ));
            async move {
                call(
                    &b,
                    tagged("node-1", "Build the lighthouse scene", &[]),
                    context(),
                )
                .await
            }
        };
        use WorkerRunStatus::{Blocked, Failed};
        let asked = go(Blocked, "blocked", question).await;
        assert_eq!(
            asked.blocked_reason.as_ref().map(text),
            Some(question.to_owned())
        );
        let tagged_run = go(Blocked, "blocked:ask_user", question).await;
        assert!(text(&tagged_run.output).contains("blocked:ask_user"));
        assert!(text(&tagged_run.output).contains(question));
        let failed = go(Failed, "terminal-failure", report).await;
        assert_eq!(text(&failed.output), report);
        assert!(failed.blocked_reason.is_none());
    });
}
