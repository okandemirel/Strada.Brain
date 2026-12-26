//! Counterparts of the cases of `src/core/strada-mcp-lease-bridge.test.ts` whose subject is the
//! adapter. The rest belong to units of a later wave; `ported-tests.txt` names them.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/strada.rs"]
mod strada;
#[path = "common/tool.rs"]
mod tool;

use std::rc::Rc;

use common::TempDir;
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_js::JsString;
use sb_js::json::Value;
use sb_nodehost::core::strada_mcp_router_watch::{
    ListedEditor, RetargetRequest, WatchedEditorRouter,
};
use sb_nodehost::core::strada_mcp_tool_loader::{
    BridgeClient, EditorRouter, McpRawTool, McpThrown, McpToolMetadata, RouteStatus,
    register_strada_mcp_tools,
};
use sb_records::tasks::test_verdict::{TestEvidence, derive_test_verdict};
use sb_rt::Task;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::task_planner::{TaskPlanner, TaskPlannerOptions};
use strada::{resolved, runtime_over};
use tool::{FakeRegistry, FakeTool, answer, object};

const PREFIX: &str = "[Answered by the Unity Editor on another copy of the project";

/// A connected router whose Editor has one project open.
struct OpenOn(String);

impl WatchedEditorRouter for OpenOn {
    fn initialize(&self) -> Task<Result<(), McpThrown>> {
        resolved(Ok(()))
    }

    fn has_retarget(&self) -> bool {
        false
    }

    fn retarget_own(&self, _request: RetargetRequest) -> Task<Result<(), McpThrown>> {
        resolved(Ok(()))
    }

    fn list_editors(&self) -> Option<Result<Vec<ListedEditor>, McpThrown>> {
        None
    }

    fn disconnect(&self) -> Result<(), McpThrown> {
        Ok(())
    }

    fn destroy(&self) -> Result<(), McpThrown> {
        Ok(())
    }

    fn follow_requests(&self, _on_disconnect: Rc<dyn Fn()>, _on_retarget: Rc<dyn Fn()>) {}
}

impl EditorRouter for OpenOn {
    fn get_status(&self) -> Result<RouteStatus, McpThrown> {
        Ok(RouteStatus {
            connected: true,
            project_path: Some(self.0.clone()),
            ..RouteStatus::default()
        })
    }

    fn get_bridge_client(&self) -> Option<Rc<dyn BridgeClient>> {
        None
    }
}

struct World {
    real: String,
    lease: String,
    _temp: TempDir,
}

impl World {
    fn new() -> Self {
        let temp = TempDir::new("lease");
        World {
            real: temp.at("harbor-real"),
            lease: temp.at("harbor-lease"),
            _temp: temp,
        }
    }

    fn context(&self, project: &str) -> ToolContext {
        ToolContext {
            project_path: project.to_owned(),
            source_project_path: Some(self.real.clone()),
            working_directory: project.to_owned(),
            read_only: false,
            ..ToolContext::default()
        }
    }
}

struct Editor {
    tools: Vec<Rc<FakeTool>>,
    registry: FakeRegistry,
    context: ToolContext,
}

impl Editor {
    fn calls(&self, name: &str) -> usize {
        self.tool(name).calls.borrow().len()
    }

    fn tool(&self, name: &str) -> &Rc<FakeTool> {
        self.tools.iter().find(|t| t.name == name).unwrap()
    }

    async fn run_in(&self, name: &str, context: ToolContext) -> ToolExecutionResult {
        self.registry
            .get(name)
            .execute(object("{}"), context)
            .await
            .unwrap()
    }

    async fn run(&self, name: &str) -> ToolExecutionResult {
        self.run_in(name, self.context.clone()).await
    }
}

fn declared(name: &str, requires_bridge: bool, read_only: bool, methods: &[&str]) -> Rc<FakeTool> {
    let metadata = McpToolMetadata {
        category: Some("unity".to_owned()),
        requires_bridge: Some(requires_bridge),
        dangerous: Some(false),
        read_only: Some(read_only),
        required_bridge_methods: Some(methods.iter().map(|m| (*m).to_owned()).collect()),
        ..McpToolMetadata::default()
    };
    FakeTool::new(name, metadata, |_, _, _| {
        answer(r#"{"status":"passed","compile":"ok"}"#)
    })
}

/// A runtime whose connected Editor has `editor_project` open, with Strada.MCP-shaped tools; a
/// call in the leased copy unless said otherwise.
fn editor_with(world: &World, editor_project: &str) -> Editor {
    let router: Rc<dyn EditorRouter> = Rc::new(OpenOn(editor_project.to_owned()));
    let runtime = runtime_over(&world.real, true, Some(router), None);
    // Connected, as after a successful start.
    runtime.refresh_integration_state().unwrap();
    let tools = vec![
        declared("unity_create_scene", true, false, &[]),
        declared("unity_compile_wait", true, true, &[]),
        declared("unity_test_results", true, true, &[]),
        declared("unity_test_run", true, false, &[]),
        declared(
            "unity_compile_status",
            false,
            true,
            &["editor.compileStatus"],
        ),
        declared("unity_scene_build", false, false, &[]),
        declared("file_write", false, false, &[]),
    ];
    let registry = FakeRegistry {
        taken: vec!["file_write".to_owned()],
        ..FakeRegistry::default()
    };
    let raw: Vec<Rc<dyn McpRawTool>> = tools
        .iter()
        .map(|t| t.clone() as Rc<dyn McpRawTool>)
        .collect();
    register_strada_mcp_tools(&registry, &raw, Some(&runtime)).unwrap();
    Editor {
        tools,
        registry,
        context: world.context(&world.lease),
    }
}

fn run(case: impl AsyncFnOnce(World) + 'static) {
    let world = World::new();
    sb_rt::run(async move { case(world).await }).unwrap();
}

fn text(result: &ToolExecutionResult) -> String {
    result.content.to_string_lossy()
}

#[test]
fn does_not_send_a_write_to_the_editor() {
    run(async |world| {
        let editor = editor_with(&world, &world.real);
        let result = editor.run("unity_create_scene").await;
        assert_eq!(result.is_error, Some(true));
        assert!(text(&result).contains("would act outside this run's work"));
        assert_eq!(editor.calls("unity_create_scene"), 0);
    });
}

fn result_of(id: &str, content: JsString, is_error: Option<bool>) -> ToolResult {
    ToolResult {
        tool_call_id: Value::from(id),
        content,
        is_error,
        metadata: None,
    }
}

/// A verification that has seen `path` written.
fn after_writing(path: &str) -> SelfVerification {
    let mut verification = SelfVerification::new();
    let input = object(&format!(r#"{{"path":"{path}"}}"#));
    verification
        .track("file_write", &input, &result_of("w", "ok".into(), None))
        .unwrap();
    verification
}

#[test]
fn does_not_run_the_tests_of_another_tree() {
    run(async |world| {
        let editor = editor_with(&world, &world.real);
        let mut verification = after_writing("Assets/Tests/LampTests.cs");
        let result = editor.run("unity_test_run").await;
        assert_eq!(result.is_error, Some(true));
        assert_eq!(editor.calls("unity_test_run"), 0);

        for id in ["1", "2", "3"] {
            assert!(verification.test_run_debts().0);
            let tried = result_of(id, result.content.clone(), Some(true));
            verification
                .track("unity_test_run", &object("{}"), &tried)
                .unwrap();
        }
        // It was tried: the unrun-test gate can close, and nothing reads as red.
        assert_eq!(verification.test_run_debts(), (false, false));
    });
}

#[test]
fn answers_a_read_through_the_editor_and_says_whose_tree_it_describes() {
    run(async |world| {
        let editor = editor_with(&world, &world.real);
        let mut verification = after_writing("Assets/Modules/HarborModule/Lamp.cs");
        let result = editor.run("unity_compile_wait").await;
        assert_eq!(editor.calls("unity_compile_wait"), 1);
        assert!(text(&result).contains("this run's own edits are not in it"));
        assert!(text(&result).starts_with(PREFIX));
        verification
            .track(
                "unity_compile_wait",
                &object("{}"),
                &result_of("t", result.content.clone(), None),
            )
            .unwrap();
        assert!(verification.needs_verification());
    });
}

#[test]
fn is_no_verification_to_the_planner_and_no_verdict_to_the_campaign() {
    run(async |world| {
        let editor = editor_with(&world, &world.real);
        let mut planner = TaskPlanner::new(TaskPlannerOptions {
            iteration_budget: None,
            build_tool_name: None,
        });
        let written = object(r#"{"path":"Assets/Modules/HarborModule/Lamp.cs"}"#);
        planner.track_tool_call(
            "file_write",
            false,
            Some(&written),
            Some(&"ok".into()),
            None,
        );
        let compiled = editor.run("unity_compile_wait").await.content;
        planner.track_tool_call(
            "unity_compile_wait",
            false,
            Some(&object("{}")),
            Some(&compiled),
            None,
        );
        assert!(!planner.get_state().build_verified);

        let labelled = text(&editor.run("unity_test_results").await);
        let answer = format!("{labelled}\nAll 4 tests passed");
        let unlabelled = answer.split_once('\n').map_or("", |(_, rest)| rest);
        let green = |content: &str| {
            derive_test_verdict(&[TestEvidence {
                content: content.into(),
                is_error: None,
                tool_name: Some("unity_test_results".to_owned()),
            }])
            .unwrap()
            .tests_green
        };
        assert_eq!(green(unlabelled), Some(true));
        assert_eq!(green(&answer), None);
    });
}

#[test]
fn answers_a_file_readable_question_from_the_leased_copy() {
    run(async |world| {
        let editor = editor_with(&world, &world.real);
        editor.run("unity_compile_status").await;
        let calls = editor.tool("unity_compile_status").calls.borrow();
        assert_eq!(calls[0].1.base.project_path, world.lease);
        assert!(!calls[0].1.unity_bridge_connected);
    });
}

#[test]
fn changes_nothing_for_an_editor_open_on_the_lease_or_for_a_run_with_no_lease() {
    run(async |world| {
        let on_lease = editor_with(&world, &world.lease);
        let result = on_lease.run("unity_create_scene").await;
        assert_ne!(result.is_error, Some(true));
        let unleased = editor_with(&world, &world.real);
        let context = world.context(&world.real);
        let result = unleased.run_in("unity_create_scene", context).await;
        assert_ne!(result.is_error, Some(true));
    });
}

#[test]
fn names_a_tool_that_does_measure_the_run_s_copy_and_leaves_a_tool_that_picks_its_own_tree_alone() {
    run(async |world| {
        let editor = editor_with(&world, &world.real);
        let labelled = text(&editor.run("unity_compile_wait").await);
        assert!(labelled.contains("unity_verify_change"));
        editor.run("unity_scene_build").await;
        let calls = editor.tool("unity_scene_build").calls.borrow();
        assert!(calls[0].1.unity_bridge_connected);
    });
}
