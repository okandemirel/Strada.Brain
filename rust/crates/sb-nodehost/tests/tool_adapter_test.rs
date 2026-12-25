//! Counterparts of the cases of `src/core/mcp-argument-coercion.test.ts`,
//! `mcp-allowed-paths.test.ts`, `strada-mcp-batch-context.test.ts` and
//! `mcp-tool-timeout.test.ts`: what the registered adapter does with a call. Real timers there,
//! virtual time here.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/strada.rs"]
mod strada;
#[path = "common/tool.rs"]
mod tool;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::traits::VaultDirectory;
use sb_js::json::{Object, Value};
use sb_nodehost::core::strada_mcp_tool_loader::{
    McpRawTool, McpToolMetadata, StradaMcpRuntime, coerce_declared_types,
    register_strada_mcp_tools, resolve_allowed_paths,
};
use sb_rt::{AbortController, AbortReason, Task, sleep, start, use_virtual_time};
use tool::{FakeRegistry, FakeTool, answer, answer_after, object};

fn run(case: impl Future<Output = ()> + 'static) {
    sb_rt::run(async move {
        use_virtual_time();
        case.await;
    })
    .unwrap();
}

const SCENE_BUILD_SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "spec": { "type": "object" },
    "specPath": { "type": "string" },
    "emitBootTest": { "type": "boolean" },
    "angles": { "type": "integer" },
    "scale": { "type": "number" },
    "tags": { "type": "array" },
    "note": { "type": "string" }
  }
}"#;

fn coerced(input: &str) -> Option<Object> {
    coerce_declared_types(&object(input), &object(SCENE_BUILD_SCHEMA))
}

#[test]
fn reads_the_call_the_live_run_failed_on() {
    let spec = r#"{"specVersion":1,"scene":{"path":"Assets/Scenes/Boot.unity","addToBuildSettings":true}}"#;
    let mut input = Object::new();
    input.insert("spec", spec);
    input.insert("emitBootTest", "true");
    let mut expected = Object::new();
    expected.insert("spec", Value::Object(object(spec)));
    expected.insert("emitBootTest", true);
    assert_eq!(
        coerce_declared_types(&input, &object(SCENE_BUILD_SCHEMA)),
        Some(expected)
    );
}

#[test]
fn converts_each_declared_kind_and_only_from_text_that_really_is_one() {
    assert_eq!(
        coerced(r#"{"tags":"[\"a\",\"b\"]","angles":"6","scale":"1.5","emitBootTest":"false"}"#),
        Some(object(
            r#"{"tags":["a","b"],"angles":6,"scale":1.5,"emitBootTest":false}"#
        ))
    );
}

// `None` is the original's "the very object that came in".
#[test]
fn leaves_a_declared_string_alone_even_when_it_looks_like_json() {
    assert_eq!(
        coerced(r#"{"specPath":"{\"not\": \"a path\"}","note":"42"}"#),
        None
    );
}

#[test]
fn passes_through_text_that_does_not_convert_so_the_tool_still_answers_for_it() {
    assert_eq!(
        coerced(r#"{"spec":"{ not json","emitBootTest":"yes","angles":"six","tags":"a, b"}"#),
        None
    );
}

#[test]
fn does_not_take_an_array_for_an_object_nor_an_object_for_an_array() {
    assert_eq!(coerced(r#"{"spec":"[\"a\"]","tags":"{\"a\":1}"}"#), None);
}

#[test]
fn keeps_a_fractional_value_out_of_an_integer_field() {
    assert_eq!(coerced(r#"{"angles":"2.5"}"#), None);
    assert_eq!(
        coerced(r#"{"scale":"2.5"}"#),
        Some(object(r#"{"scale":2.5}"#))
    );
}

#[test]
fn invents_no_key_and_touches_nothing_a_schema_does_not_declare() {
    assert_eq!(
        coerced(r#"{"whatever":"{\"a\":1}","spec":"{\"a\":1}"}"#),
        Some(object(r#"{"whatever":"{\"a\":1}","spec":{"a":1}}"#))
    );
}

#[test]
fn returns_the_input_untouched_when_the_schema_declares_no_properties() {
    let input = object(r#"{"spec":"{\"a\":1}"}"#);
    for schema in [r#"{"type":"object"}"#, "{}"] {
        assert_eq!(coerce_declared_types(&input, &object(schema)), None);
    }
}

#[test]
fn accepts_a_union_type_the_way_the_schema_writes_it() {
    let schema = object(r#"{"properties":{"value":{"type":["object","null"]}}}"#);
    assert_eq!(
        coerce_declared_types(&object(r#"{"value":"{\"a\":1}"}"#), &schema),
        Some(object(r#"{"value":{"a":1}}"#))
    );
}

fn context(project: &str) -> ToolContext {
    ToolContext {
        project_path: project.to_owned(),
        working_directory: project.to_owned(),
        read_only: false,
        ..ToolContext::default()
    }
}

fn register(tools: &[Rc<FakeTool>], runtime: Option<&Rc<StradaMcpRuntime>>) -> FakeRegistry {
    let registry = FakeRegistry::default();
    let tools: Vec<Rc<dyn McpRawTool>> = tools
        .iter()
        .map(|t| t.clone() as Rc<dyn McpRawTool>)
        .collect();
    register_strada_mcp_tools(&registry, &tools, runtime).unwrap();
    registry
}

#[test]
fn hands_the_tool_the_object_the_model_sent_as_text() {
    run(async {
        let tool = FakeTool::with_schema(
            "unity_scene_build",
            r#"{"type":"object","properties":{"spec":{"type":"object"},"emitBootTest":{"type":"boolean"}}}"#,
            McpToolMetadata::default(),
            |_, _, _| answer("ok"),
        );
        let registry = register(std::slice::from_ref(&tool), None);
        let input = object(r#"{"spec":"{\"specVersion\":1}","emitBootTest":"true"}"#);
        registry
            .get("unity_scene_build")
            .execute(input, context("/p"))
            .await
            .unwrap();
        assert_eq!(
            tool.calls.borrow()[0].0,
            object(r#"{"spec":{"specVersion":1},"emitBootTest":true}"#)
        );
    });
}

fn paths(list: &[&str]) -> Vec<String> {
    list.iter().map(|p| (*p).to_owned()).collect()
}

const PROJECT: &str = "/Users/dev/MyGame";
const LEASE: &str = "/tmp/strada-workspaces/task-abc";

fn allowed(configured: &[&str], project: &str) -> Option<Vec<String>> {
    resolve_allowed_paths(Some(&paths(configured)), project)
}

#[test]
fn adds_the_lease_path_when_the_configured_list_does_not_cover_it() {
    assert_eq!(allowed(&[PROJECT], LEASE), Some(paths(&[PROJECT, LEASE])));
}

#[test]
fn leaves_the_list_untouched_when_it_already_covers_the_call() {
    assert_eq!(allowed(&[PROJECT], PROJECT), Some(paths(&[PROJECT])));
    let below = format!("{PROJECT}/Assets");
    assert_eq!(allowed(&[PROJECT], &below), Some(paths(&[PROJECT])));
}

#[test]
fn recognises_the_configured_project_however_the_call_spells_it() {
    for spelled in ["/Users/dev/./MyGame", "/Users/other/../dev/MyGame/Assets"] {
        assert_eq!(allowed(&[PROJECT], spelled), Some(paths(&[PROJECT])));
    }
}

#[test]
fn keeps_an_unrestricted_configuration_unrestricted() {
    assert_eq!(allowed(&[], LEASE), Some(Vec::new()));
    assert_eq!(resolve_allowed_paths(None, LEASE), None);
}

#[test]
fn preserves_a_deliberately_narrowed_configuration() {
    let narrowed = format!("{PROJECT}/Assets/Scripts");
    let below = format!("{narrowed}/Sub");
    assert_eq!(allowed(&[&narrowed], &below), Some(paths(&[&narrowed])));
    assert_eq!(
        allowed(&[&narrowed], LEASE),
        Some(paths(&[&narrowed, LEASE]))
    );
}

struct NoVaults;

impl VaultDirectory for NoVaults {
    fn get_init_state(
        &self,
        _id: String,
    ) -> Result<Option<sb_contracts::vault::vault_registry::VaultInitState>, AppError> {
        Ok(None)
    }

    fn resolve(
        &self,
        _requested: String,
    ) -> Result<Option<Rc<dyn sb_contracts::vault::vault_interface::IVault>>, AppError> {
        Ok(None)
    }

    fn ids(&self) -> Result<Vec<String>, AppError> {
        Ok(Vec::new())
    }

    fn list(&self) -> Result<Vec<Rc<dyn sb_contracts::vault::vault_interface::IVault>>, AppError> {
        Ok(Vec::new())
    }

    fn resolve_vault_for_path(
        &self,
        _abs_or_rel_path: String,
        _cwd: Option<String>,
    ) -> Result<Option<Rc<dyn sb_contracts::vault::vault_interface::IVault>>, AppError> {
        Ok(None)
    }
}

/// The context a batched operation receives, through the registered adapter.
async fn context_seen_by_batched_tool(runtime: Option<Rc<StradaMcpRuntime>>) {
    let batch = FakeTool::new("batch_execute", McpToolMetadata::default(), |_, _, _| {
        answer("ok")
    });
    let registry = register(std::slice::from_ref(&batch), runtime.as_ref());
    let signal = AbortController::new();
    let vaults: Rc<dyn VaultDirectory> = Rc::new(NoVaults);
    let run_context = ToolContext {
        source_project_path: Some("/work/project".to_owned()),
        user_id: Some("person-1".to_owned()),
        chat_id: Some("chat-1".to_owned()),
        signal: Some(signal.signal().clone()),
        vault_registry: Some(vaults.clone()),
        ..context("/work/lease")
    };
    registry
        .get("batch_execute")
        .execute(Object::new(), run_context)
        .await
        .unwrap();
    let calls = batch.calls.borrow();
    let seen = &calls[0].1.base;
    assert_eq!(seen.source_project_path.as_deref(), Some("/work/project"));
    assert_eq!(seen.project_path, "/work/lease");
    assert_eq!(seen.user_id.as_deref(), Some("person-1"));
    assert_eq!(seen.chat_id.as_deref(), Some("chat-1"));
    assert!(Rc::ptr_eq(seen.vault_registry.as_ref().unwrap(), &vaults));
    // The same signal: aborting the run's aborts what the tool holds.
    signal.abort(AbortReason::Aborted);
    assert!(seen.signal.as_ref().unwrap().aborted());
}

#[test]
fn is_the_run_s_own_context_with_a_loaded_runtime() {
    run(async {
        let runtime = strada::runtime_over("/work/project", false, None, None);
        context_seen_by_batched_tool(Some(runtime)).await;
    });
}

#[test]
fn is_the_run_s_own_context_with_no_runtime() {
    run(context_seen_by_batched_tool(None));
}

fn timed(timeout_ms: Option<f64>) -> McpToolMetadata {
    McpToolMetadata {
        requires_bridge: Some(false),
        dangerous: Some(false),
        read_only: Some(true),
        timeout_ms: timeout_ms.map_or(Value::Undefined, Value::from),
        ..McpToolMetadata::default()
    }
}

/// A tool whose first `hang` calls never settle; later calls answer after `later_ms`.
fn hanging(name: &str, timeout_ms: f64, hang: usize, later_ms: f64) -> Rc<dyn ITool> {
    let tool = FakeTool::new(name, timed(Some(timeout_ms)), move |n, _, _| {
        if n <= hang {
            answer_after(None, "compiled")
        } else if later_ms > 0.0 {
            answer_after(Some(later_ms), "compiled")
        } else {
            answer("compiled")
        }
    });
    register(std::slice::from_ref(&tool), None).get(name)
}

#[derive(Clone)]
struct Said {
    content: String,
    is_error: bool,
}

fn call(tool: &Rc<dyn ITool>) -> Task<Said> {
    let tool = tool.clone();
    start(async move {
        let result = tool.execute(Object::new(), context("/proj")).await.unwrap();
        Said {
            content: result.content.to_string_lossy(),
            is_error: result.is_error == Some(true),
        }
    })
}

#[test]
fn gives_a_tool_the_budget_its_metadata_asks_for() {
    run(async {
        let tool = FakeTool::new("unity_verify_change", timed(Some(5_000.0)), |_, _, _| {
            answer_after(Some(60.0), "compiled")
        });
        let tool = register(std::slice::from_ref(&tool), None).get("unity_verify_change");
        assert!(call(&tool).await.content.contains("compiled"));
    });
}

/// The message a call that never returns is cut off with.
async fn cut_off_with(timeout_ms: Option<f64>) -> String {
    let tool = FakeTool::new("slow", timed(timeout_ms), |_, _, _| answer_after(None, ""));
    let tool = register(std::slice::from_ref(&tool), None).get("slow");
    call(&tool).await.content
}

// The adapter's `timeoutMs` is read there; here it shows in the refusal.
#[test]
fn still_caps_a_tool_that_declares_nothing() {
    run(async {
        assert!(cut_off_with(None).await.contains("timed out after 30000ms"));
    });
}

#[test]
fn passes_the_declared_value_through_rather_than_a_fixed_constant() {
    run(async {
        let said = cut_off_with(Some(360_000.0)).await;
        assert!(said.contains("timed out after 360000ms"));
    });
}

#[test]
fn says_the_call_was_not_cancelled_and_refuses_to_overlap_it_while_it_is_still_out() {
    run(async {
        let tool = hanging("unity_verify_change", 60.0, 1, 0.0);
        let first = call(&tool).await;
        assert!(first.is_error && first.content.contains("timed out"));
        assert!(first.content.contains("NOT cancelled"));
        let second = call(&tool).await;
        assert!(second.is_error);
        assert!(
            second
                .content
                .contains("previous 'unity_verify_change' call")
        );
        assert!(second.content.contains("has not returned yet"));
        assert!(second.content.contains("overlap"));
    });
}

#[test]
fn bounds_the_hold_a_call_that_never_returns_stops_blocking_once_the_hold_expires() {
    run(async {
        let tool = hanging("unity_verify_change", 60.0, 1, 0.0);
        assert!(call(&tool).await.is_error);
        let blocked = call(&tool).await;
        assert!(blocked.content.contains("has not returned yet"));
        let lower = blocked.content.to_ascii_lowercase();
        assert!(lower.contains("hold expires") || lower.contains("retry after"));
        sleep(200.0).await;
        let after = call(&tool).await;
        assert!(!after.content.contains("has not returned yet"));
        assert!(!after.is_error);
        assert_eq!(after.content, "compiled");
    });
}

#[test]
fn keeps_one_call_s_orphan_when_a_different_concurrent_call_of_the_same_tool_finishes() {
    run(async {
        let tool = hanging("unity_verify_change", 200.0, 1, 240.0);
        let (hung, concurrent) = (call(&tool), call(&tool));
        let (hung, concurrent) = (hung.await, concurrent.await);
        assert!(hung.is_error && hung.content.contains("timed out"));
        assert!(concurrent.is_error);
        sleep(100.0).await;
        assert!(call(&tool).await.content.contains("has not returned yet"));
    });
}

#[test]
fn clears_only_the_matching_call_the_tool_is_usable_again_as_soon_as_its_own_call_returns() {
    run(async {
        let tool = FakeTool::new("unity_verify_change", timed(Some(300.0)), |n, _, _| {
            if n == 1 {
                answer_after(Some(400.0), "compiled")
            } else {
                answer("compiled")
            }
        });
        let tool = register(std::slice::from_ref(&tool), None).get("unity_verify_change");
        assert!(call(&tool).await.is_error);
        sleep(170.0).await;
        let second = call(&tool).await;
        assert!(!second.is_error);
        assert_eq!(second.content, "compiled");
    });
}

#[test]
fn does_not_invent_a_headless_editor_for_a_tool_that_launches_none() {
    run(async {
        let tool = hanging("git_log_slow", 50.0, 1, 0.0);
        let no_editor = |text: &str| {
            let lower = text.to_ascii_lowercase();
            !lower.contains("library") && !lower.contains("editor")
        };
        assert!(no_editor(&call(&tool).await.content));
        let second = call(&tool).await;
        assert!(second.content.contains("previous 'git_log_slow' call"));
        assert!(no_editor(&second.content));
    });
}

#[test]
fn still_names_the_editor_for_a_tool_that_is_known_to_drive_one() {
    run(async {
        let tool = hanging("unity_verify_change", 50.0, 1, 0.0);
        call(&tool).await;
        assert!(call(&tool).await.content.contains("Library lock"));
    });
}
