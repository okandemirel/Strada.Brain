//! The live step graph of `agent-core/runner/v2-agent-runner.integration.test.ts`: the real
//! orchestrator, runner and monitor lifecycle over a bus that keeps what was emitted; only the
//! model is scripted.
//!
//! The original stubs the decomposer; here the real one splits the prompt, so the prompt of that
//! case is one it splits, and the scope it was given is read off the graph it drew.
#![allow(clippy::unwrap_used, clippy::string_slice)]

#[path = "../../sb-orchestrate/tests/delt1_runs/mod.rs"]
mod delt1_runs;

use std::cell::RefCell;
use std::rc::Rc;

use delt1_runs::{Model, Say, Tool, answer, js, run};
use sb_agent::agents::orchestrator::{
    Orchestrator, OrchestratorChannel, OrchestratorOptions, WorkerToolMetadata,
};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::event_bus::typed_event_bus;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_goals::goals::decompose::decomposer::DecomposerSettings;
use sb_goals::goals::goal_decomposer::GoalDecomposer;
use sb_js::json;
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, IOStrategy, RunnerMode};
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_rt::{AbortSignal, BusListener, Event, Handled, start};
use sb_web::dashboard::monitor_lifecycle::MonitorLifecycle;
use sb_web::dashboard::workspace_event_json::payload_value;
use serde_json::Value;

type Calls = Rc<RefCell<Vec<(String, Value)>>>;

/// A run of two tool batches: a plan, a read, a write, then the answer.
fn two_batches() -> Rc<Model> {
    Model::new(|_, made| match made {
        0 => Say::Text("plan"),
        1 => Say::Tool("file_read", "{}".to_owned()),
        2 => Say::Tool("edit_file", r#"{"path":"a.cs"}"#.to_owned()),
        _ => Say::Text("done"),
    })
}

fn recording_bus() -> (WorkspaceBus, Calls) {
    let bus: WorkspaceBus = typed_event_bus();
    let calls = Calls::default();
    let seen = calls.clone();
    let listener: BusListener<WorkspaceEvent> = Rc::new(move |event: &WorkspaceEvent| {
        let text = json::stringify(&payload_value(event)).unwrap();
        seen.borrow_mut().push((
            event.name().to_owned(),
            serde_json::from_str(&text).unwrap(),
        ));
        Handled::Done(Ok(()))
    });
    for name in ["monitor:dag_init", "monitor:task_update"] {
        bus.on(name, &listener);
    }
    (bus, calls)
}

struct Quiet(AbortSignal);

impl IOStrategy for Quiet {
    fn mode(&self) -> RunnerMode {
        RunnerMode::Worker
    }
    fn on_event(&self, _: ProgressInput) -> Result<(), sb_rt::Thrown> {
        Ok(())
    }
    fn deliver_final(&self, _: &sb_js::JsString, _: &AgentState) -> Result<(), sb_rt::Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.0.clone()
    }
}

struct Board {
    calls: Calls,
    lifecycle: Rc<MonitorLifecycle>,
    orchestrator: Rc<Orchestrator>,
    read: Rc<std::cell::Cell<bool>>,
}

fn board(model: &Rc<Model>, project: &str, decomposer: Option<Rc<GoalDecomposer>>) -> Board {
    let read = Rc::new(std::cell::Cell::new(false));
    let seen = read.clone();
    let tools: Vec<Rc<dyn ITool>> = vec![
        Tool::new(
            "file_read",
            "Read a file.",
            r#"{"type":"object"}"#,
            move |_, _| {
                seen.set(true);
                answer("contents".to_owned())
            },
        ),
        Tool::new(
            "edit_file",
            "Edit a file.",
            r#"{"type":"object","properties":{"path":{"type":"string"}}}"#,
            |_, _| answer("edit_file result".to_owned()),
        ),
    ];
    let channel: Rc<dyn OrchestratorChannel> = Rc::new(
        sb_orchestrate::agents::multi::delegation::capture_channel::CaptureChannel::default(),
    );
    let mut options = OrchestratorOptions::new(
        model.manager(),
        tools,
        channel,
        project.to_owned(),
        ProviderHealthRegistry::new(Default::default(), Env::default()),
    );
    delt1_runs::hooks_off().apply(&mut options);
    options.tool_metadata_record = [(
        "file_read".to_owned(),
        WorkerToolMetadata {
            read_only: Some(true),
            ..WorkerToolMetadata::default()
        },
    )]
    .into_iter()
    .collect();
    options.require_confirmation = false;
    options.read_only = false;
    options.streaming_enabled = Some(false);
    options.strada_deps = Some(StradaDepsStatus::default());
    options.goal_decomposer = decomposer;
    let orchestrator = Orchestrator::new(options).unwrap();
    let (bus, calls) = recording_bus();
    let lifecycle = Rc::new(MonitorLifecycle::new(bus));
    orchestrator.set_monitor_lifecycle(lifecycle.clone());
    Board {
        calls,
        lifecycle,
        orchestrator,
        read,
    }
}

impl Board {
    async fn run(&self, prompt: &str, conversation: Option<&str>) {
        let shell = sb_agent::agents::orchestrator::EngineShell(self.orchestrator.clone());
        let runner = sb_engine::agent_core::runner::runner_factory::select_agent_runner(
            &shell,
            RunnerMode::Worker,
        )
        .unwrap();
        let request = AgentRunRequest {
            prompt: js(prompt),
            chat_id: "chat-1".to_owned(),
            channel_type: "cli".to_owned(),
            conversation_id: conversation.map(str::to_owned),
            user_id: Some("user-1".to_owned()),
            instinct_owner: None,
            task_run_id: None,
            attachments: None,
            user_content: None,
            assigned_provider: None,
            assigned_model: None,
            parent_metric_id: None,
            workspace_lease: None,
            workspace_lease_retained: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_context: None,
            monitor_scope: None,
            worker_mode: None,
            on_usage: None,
            interactive_session: None,
            max_epochs: None,
            parent_clock_view: None,
            child_budget: None,
        };
        let signal = sb_rt::AbortController::new().signal().clone();
        start(runner.run(request, Rc::new(Quiet(signal))))
            .await
            .unwrap();
        self.orchestrator.dispose().await;
    }

    /// The graphs that carry step cards.
    fn step_graphs(&self) -> Vec<Value> {
        self.calls
            .borrow()
            .iter()
            .filter(|(event, payload)| {
                event == "monitor:dag_init"
                    && payload["nodes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|n| n["id"].as_str().unwrap().starts_with("step-"))
            })
            .map(|(_, payload)| payload.clone())
            .collect()
    }

    fn step_updates(&self) -> Vec<Value> {
        self.calls
            .borrow()
            .iter()
            .filter(|(event, payload)| {
                event == "monitor:task_update"
                    && payload["nodeId"]
                        .as_str()
                        .is_some_and(|id| id.starts_with("step-"))
            })
            .map(|(_, payload)| payload.clone())
            .collect()
    }
}

fn goal_node(id: &str, parent: Option<&str>, task: &str, depth: f64) -> GoalNode {
    GoalNode {
        id: id.to_owned(),
        parent_id: parent.map(str::to_owned),
        task: task.into(),
        depends_on: Vec::new(),
        depth,
        status: GoalStatus::Pending,
        result: None,
        error: None,
        created_at: 1.0,
        updated_at: 1.0,
        started_at: None,
        completed_at: None,
        retry_count: None,
        redecomposition_count: None,
        review_status: None,
        review_iterations: None,
    }
}

fn goal_tree() -> GoalTree {
    let mut nodes = GoalNodes::new();
    for node in [
        goal_node("goal_root", None, "Root", 0.0),
        goal_node("goal_child_1", Some("goal_root"), "Child", 1.0),
    ] {
        nodes.set(node.id.clone(), node);
    }
    GoalTree {
        root_id: "goal_root".to_owned(),
        session_id: "s".to_owned(),
        task_description: "d".into(),
        nodes,
        created_at: 1.0,
        plan_summary: None,
    }
}

#[test]
fn a_plain_run_emits_a_step_graph_with_aligned_ids() {
    run(async || {
        let dir = tempfile::TempDir::new().unwrap();
        let model = two_batches();
        let board = board(&model, &dir.path().to_string_lossy(), None);
        board
            .lifecycle
            .request_start("chat-1", js("do the thing"), None);
        board.calls.borrow_mut().clear();

        board.run("do the thing", None).await;

        assert!(board.read.get(), "the read batch never ran");
        let graphs = board.step_graphs();
        assert!(graphs.len() >= 2, "{graphs:?}");
        let last = graphs.last().unwrap();
        let nodes = last["nodes"].as_array().unwrap();
        let ids: Vec<&str> = nodes.iter().map(|n| n["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["step-0", "step-1"]);
        assert_eq!(nodes[0]["status"], "completed");
        assert_eq!(nodes[1]["status"], "executing");
        for update in board.step_updates() {
            let id = update["nodeId"].as_str().unwrap();
            assert!(
                ids.contains(&id),
                "an update for a card no graph declared: {id}"
            );
        }
        for graph in &graphs {
            assert_eq!(graph["rootId"], last["rootId"]);
        }
    });
}

#[test]
fn a_decomposed_run_emits_no_step_cards() {
    run(async || {
        let dir = tempfile::TempDir::new().unwrap();
        let model = two_batches();
        let board = board(&model, &dir.path().to_string_lossy(), None);
        board
            .lifecycle
            .request_start("chat-1", js("do the thing"), None);
        board
            .lifecycle
            .goal_decomposed("chat-1", &goal_tree(), None);
        board.calls.borrow_mut().clear();

        board.run("do the thing", None).await;

        assert!(board.read.get(), "the read batch never ran");
        assert_eq!(board.step_graphs(), Vec::<Value>::new());
        assert_eq!(board.step_updates(), Vec::<Value>::new());
    });
}

#[test]
fn a_real_decomposition_under_another_scope_than_the_chat_suppresses_step_cards() {
    run(async || {
        let dir = tempfile::TempDir::new().unwrap();
        let project = dir.path().to_string_lossy().into_owned();
        let planner = Model::new(|_, _| {
            Say::Text(
                r#"{"nodes":[{"id":"s1","task":"Wire the input","dependsOn":[],"needsFurtherDecomposition":false}]}"#,
            )
        });
        let decomposer = GoalDecomposer::new(
            Some(
                sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders::get_provider(
                    &*planner.manager(),
                    "planner",
                )
                .unwrap(),
            ),
            ProviderHealthRegistry::new(Default::default(), Env::default()),
            Rc::new(Env::from([("STRADA_HOME".to_owned(), project.clone())])),
            DecomposerSettings {
                max_depth: 3.0,
                outage_backoff_ms: vec![0.0],
                streaming_enabled: Some(false),
            },
        );
        let model = two_batches();
        let board = board(&model, &project, Some(decomposer));
        board
            .lifecycle
            .request_start("profile-9", js("do the thing"), None);
        board.calls.borrow_mut().clear();

        board
            .run(
                "Build the board module with its config, DI installer, systems and the input \
                 wiring for the first playable level.",
                Some("profile-9"),
            )
            .await;

        assert_eq!(planner.calls.borrow().len(), 1, "the run did not decompose");
        assert!(board.read.get(), "the read batch never ran");
        // The goal graph was drawn under the conversation, not under the chat.
        let goal_graphs: Vec<Value> = board
            .calls
            .borrow()
            .iter()
            .filter(|(event, _)| event == "monitor:dag_init")
            .map(|(_, payload)| payload.clone())
            .collect();
        assert!(!goal_graphs.is_empty());
        assert!(
            goal_graphs
                .iter()
                .all(|g| g["conversationId"] == "profile-9"),
            "{goal_graphs:?}"
        );
        assert_eq!(board.step_graphs(), Vec::<Value>::new());
        assert_eq!(board.step_updates(), Vec::<Value>::new());
    });
}
