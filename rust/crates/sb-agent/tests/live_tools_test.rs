//! What a run was built with reads the tools the class holds at the time of the reading: a tool
//! can be added and removed while the run goes on.

#![allow(clippy::unwrap_used)]

mod common;

use std::rc::Rc;

use common::*;
use sb_agent::agents::orchestrator::{EngineShell, Orchestrator, WorkerToolMetadata};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::goals::types::{GoalNode, GoalStatus, GoalTree};
use sb_engine::agent_core::engine::reflection::ReflectionDeps;
use sb_engine::agent_core::engine::setup::{SetupDeps, setup_agent_core_run};
use sb_engine::agent_core::runner::orchestrator_port::AgentRunSetupInput;
use sb_js::json::Object;
use sb_kernel::agent_core::control::iteration_health_core_adapter::IterationHealthCoreAdapter;
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_prompt::agents::orchestrator_context_builder::context::layers::build_context_layers;
use sb_replay::TempDir;

fn run(body: impl std::future::Future<Output = ()> + 'static) {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/live.log", logs.path())).unwrap();
    sb_rt::run(body).unwrap();
}

const WRITER: &str = "unity_scene_edit";

fn add_writer(o: &Orchestrator) {
    let tool: Rc<dyn ITool> = Rc::new(Tool {
        name: WRITER.to_owned(),
        description: "Edits a scene".to_owned(),
        schema: Object::new(),
    });
    let metadata = WorkerToolMetadata {
        read_only: Some(false),
        ..WorkerToolMetadata::default()
    };
    o.put_tool_for_tests(tool, metadata);
}

fn input() -> AgentRunSetupInput {
    AgentRunSetupInput {
        prompt: "do the thing".into(),
        chat_id: "chat-1".to_owned(),
        channel_type: "web".to_owned(),
        user_id: None,
        instinct_owner: None,
        conversation_id: None,
        attachments: None,
        user_content: None,
        mode: RunnerMode::Interactive,
        assigned_provider: None,
        assigned_model: None,
        task_run_id: None,
        parent_metric_id: None,
        on_usage: None,
        workspace_lease: None,
        workspace_lease_retained: None,
        workspace_policy: None,
        goal_context: None,
        monitor_scope: None,
    }
}

#[test]
fn a_writer_added_during_the_run_ends_its_read_only_streak() {
    run(async {
        let mut opts = options(
            Rc::new(Providers(Scripted::silent())),
            Vec::new(),
            Rc::default(),
            "/project",
        );
        opts.test_hooks.leave_profile = true;
        let o = Orchestrator::new(opts).unwrap();
        let health = Rc::new(IterationHealthTracker::new());
        let adapter = Rc::new(IterationHealthCoreAdapter::new(health.clone(), ""));
        let (_, run) =
            setup_agent_core_run(Rc::new(EngineShell(o.clone())), input(), health, adapter)
                .await
                .unwrap();
        let tracker = run.control_loop_tracker.clone().unwrap();
        let after_writer = || {
            let mut tracker = tracker.borrow_mut();
            tracker.mark_tool_execution(Some("file_read"), None, None);
            tracker.mark_tool_execution(Some(WRITER), None, None);
            tracker.get_consecutive_read_only_tool_calls()
        };
        assert_eq!(after_writer(), 2, "a name nobody holds is a reader");
        add_writer(&o);
        assert_eq!(after_writer(), 0, "the writer ends the streak");
        o.remove_tool(WRITER);
        assert_eq!(after_writer(), 2, "it is gone again");
    });
}

#[test]
fn held_intervention_dependencies_see_a_tool_added_later() {
    run(async {
        let o = plain();
        let deps = EngineShell(o.clone())
            .build_intervention_deps(Rc::new(|| "base".into()))
            .unwrap();
        let known = || {
            let context = deps.clarification_context();
            context.tool_metadata_by_name.get(WRITER).copied()
        };
        assert_eq!(known(), None);
        add_writer(&o);
        assert_eq!(known(), Some(Some(false)));
        o.remove_tool(WRITER);
        assert_eq!(known(), None);
    });
}

fn tree(task: &str) -> GoalTree {
    let node = GoalNode {
        id: "g1".to_owned(),
        parent_id: None,
        task: task.into(),
        depends_on: Vec::new(),
        depth: 1.0,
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
    };
    GoalTree {
        root_id: "g0".to_owned(),
        session_id: "scope".to_owned(),
        task_description: task.into(),
        nodes: [("g1".to_owned(), node)].into_iter().collect(),
        created_at: 1.0,
        plan_summary: None,
    }
}

/// The section is written after the memory layers were awaited, from the map as it is then.
#[test]
fn open_tasks_show_the_goal_tree_held_when_the_section_is_written() {
    run(async {
        let o = plain();
        let context = EngineShell(o.clone()).get_context_builder_context();
        let open_tasks = || {
            let context = context.clone();
            let layers = build_context_layers(
                context,
                "scope".to_owned(),
                "chat-1".to_owned(),
                "do the thing".into(),
                None,
                None,
                None,
            );
            async move { layers.await.unwrap().context.to_string_lossy() }
        };
        assert!(!open_tasks().await.contains("Open Tasks"));
        o.put_goal_tree_for_tests("scope", tree("Paint the fence"));
        assert!(open_tasks().await.contains("- Paint the fence — pending"));
        o.put_goal_tree_for_tests("scope", tree("Mend the gate"));
        assert!(open_tasks().await.contains("- Mend the gate — pending"));
    });
}
