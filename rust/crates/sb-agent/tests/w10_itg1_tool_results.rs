//! `batch-result-tracking.test.ts`, `batch-file-content-fidelity.test.ts` and
//! `file-content-fidelity.test.ts`: what `executeToolCalls` hands the model, and what the
//! verification gates learn from a `batch_execute` call.
#![allow(clippy::unwrap_used)]

mod ag2_turns_support;

use std::rc::Rc;

use ag2_turns_support::*;
use sb_agent::agents::orchestrator::Orchestrator;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::learning::error_signature::ErrorSignature;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_tools::agents::tools::file_edit::FileEditTool;
use sb_tools::agents::tools::file_read::FileReadTool;
use sb_tools::agents::tools::search::GrepSearchTool;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    ToolExecutionMode, ToolExecutionOptions,
};
use sb_turn::agents::orchestrator_tool_execution::{
    Recovering, ToolTrackingParams, track_and_record_tool_results,
};
use sb_verify::agents::autonomy::error_recovery::{ErrorAnalysis, ErrorRecoveryEngine};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};
use sb_verify::agents::autonomy::task_planner::{TaskPlanner, TaskPlannerOptions};

struct Silent;

impl Recovering for Silent {
    fn analyze(&mut self, _: &str, _: &ToolResult) -> Result<Option<ErrorAnalysis>, AppError> {
        Ok(None)
    }
}

fn no_emit(
    _: &str,
    _: &ToolCall,
    _: &ToolResult,
    _: Option<&ErrorSignature>,
) -> Result<(), AppError> {
    Ok(())
}

thread_local! {
    /// Where a test's failed calls are archived, as vitest's temp root holds the originals'.
    static ARCHIVE: sb_replay::TempDir = sb_replay::TempDir::new().unwrap();
}

fn orchestrator(tools: Vec<Rc<dyn ITool>>, project: &str) -> Rc<Orchestrator> {
    let model = Model::new(queued(Vec::new(), None));
    let channel = Rc::new(Chan::default());
    let mut options = options(&model, tools, &channel, project);
    options.env = Some(Rc::new(sb_log::runtime_paths::Env::from([(
        "STRADA_TOOL_FAILURE_DIR".to_owned(),
        ARCHIVE.with(sb_replay::TempDir::path),
    )])));
    Orchestrator::new(options).unwrap()
}

fn call_of(id: &str, name: &str, input: Value) -> ToolCall {
    ToolCall {
        id: Value::from(id),
        name: name.to_owned().into(),
        input,
        provider_metadata: None,
    }
}

async fn execute(orch: &Rc<Orchestrator>, chat: &str, calls: Vec<ToolCall>) -> Vec<ToolResult> {
    let options = ToolExecutionOptions {
        mode: Some(ToolExecutionMode::Background),
        ..ToolExecutionOptions::default()
    };
    orch.execute_tool_calls_for_tests(chat, calls, options)
        .await
        .unwrap()
}

#[allow(clippy::too_many_arguments)]
fn track(
    chat: &str,
    calls: &[ToolCall],
    results: &mut [ToolResult],
    planner: &mut TaskPlanner,
    verification: &mut SelfVerification,
    conformance: &mut StradaConformanceGuard,
    recovery: &mut dyn Recovering,
) {
    let mut journal = ExecutionJournal::new(&JsString::from(""));
    track_and_record_tool_results(ToolTrackingParams {
        chat_id: chat,
        tool_calls: calls,
        tool_results: results,
        task_planner: planner,
        self_verification: verification,
        strada_conformance: conformance,
        error_recovery: recovery,
        execution_journal: &mut journal,
        agent_phase: AgentPhase::Executing,
        provider_name: "mock",
        model_id: None,
        emit_tool_result: &no_emit,
        worker_collector: None,
        workspace_id: None,
    })
    .unwrap();
}

fn guard() -> StradaConformanceGuard {
    let installed = StradaDepsStatus {
        core_installed: true,
        ..StradaDepsStatus::default()
    };
    StradaConformanceGuard::new(Some(installed), ConformanceGuardOptions::default())
}

fn operation(tool: &str, path: Option<&str>, content: Option<&str>) -> Value {
    let mut input = Object::new();
    if let Some(path) = path {
        input.insert("path", path);
    }
    if let Some(content) = content {
        input.insert("content", content);
    }
    let mut operation = Object::new();
    operation.insert("tool", tool);
    operation.insert("input", Value::Object(input));
    Value::Object(operation)
}

// ─── batch-result-tracking.test.ts ───────────────────────────────────────────

#[test]
fn is_cut_for_the_model_and_still_shows_the_trackers_every_operation() {
    run(async {
        let module = "Assets/Modules/HarborModule";
        let operations = vec![
            operation("unity_playmode_verify", None, None),
            operation("file_read", Some(&format!("{module}/Harbor.cs")), None),
            operation("file_read", Some(&format!("{module}/Tide.cs")), None),
            operation(
                "file_write",
                Some(&format!("{module}/Lamp.cs")),
                Some("class Lamp {}"),
            ),
            operation(
                "file_write",
                Some(&format!("{module}/Buoy.cs")),
                Some("class Buoy {}"),
            ),
        ];
        let reading = "// harbor line\n".repeat(600);
        let mut outcomes = Vec::new();
        for op in &operations {
            let tool = op
                .get("tool")
                .and_then(Value::as_str)
                .unwrap()
                .to_string_lossy();
            let mut outcome = Object::new();
            outcome.insert("tool", tool.as_str());
            outcome.insert("success", true);
            outcome.insert(
                "content",
                if tool == "file_read" {
                    reading.as_str()
                } else {
                    "ok"
                },
            );
            outcome.insert("durationMs", 1.0);
            outcomes.push(Value::Object(outcome));
        }
        let mut document = Object::new();
        document.insert("results", Value::Array(outcomes));
        document.insert("stopped", false);
        let document = json::stringify(&Value::Object(document)).unwrap();

        let batch = Mock::answering("batch_execute", &document, None);
        let mut tools: Vec<Rc<dyn ITool>> = vec![batch];
        for name in ["file_read", "file_write", "unity_playmode_verify"] {
            tools.push(Mock::answering(name, "ok", None));
        }
        let orch = orchestrator(tools, "/tmp/batch-result-tracking");
        let mut input = Object::new();
        input.insert("operations", Value::Array(operations.clone()));
        let calls = vec![call_of("b1", "batch_execute", Value::Object(input))];
        let mut results = execute(&orch, "chat1", calls.clone()).await;

        let mut planner = TaskPlanner::new(TaskPlannerOptions::default());
        let mut verification = SelfVerification::new();
        let mut conformance = guard();
        track(
            "chat1",
            &calls,
            &mut results,
            &mut planner,
            &mut verification,
            &mut conformance,
            &mut Silent,
        );

        assert!(
            results[0]
                .content
                .to_string_lossy()
                .contains("characters truncated")
        );
        let pending: Vec<String> = verification
            .get_state()
            .pending_files
            .iter()
            .map(|file| file.to_string())
            .collect();
        assert_eq!(
            pending,
            [format!("{module}/Lamp.cs"), format!("{module}/Buoy.cs")]
        );
        assert!(verification.needs_verification());
        assert_eq!(
            planner.get_state().iterations_used as usize,
            operations.len()
        );
        assert!(conformance.attempted_playmode_verification_for_tests());
        orch.dispose();
    });
}

// ─── the two fidelity files ──────────────────────────────────────────────────

const ICON: &str = "iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAAGXRFWHRTb2Z0d2FyZQBBZG9iZSBJbWFnZVJlYWR5ccllPAAAAA==";
const OVERRIDE_LINE: &str =
    "    protected override void OnUpdate() { } // ticks the movement system";

/// A project holding `A.cs` with CRLF line endings.
fn project(source: &str) -> sb_replay::TempDir {
    let dir = sb_replay::TempDir::new().unwrap();
    std::fs::write(dir.join("A.cs"), source).unwrap();
    dir
}

fn batch_source() -> String {
    [
        "using UnityEngine;",
        "public class A {",
        "    string s = \"（はい）！\";",
        &format!("    const string Icon = \"{ICON}\";"),
        OVERRIDE_LINE,
        "    string id = \"token-refresh-interval-seconds\";",
        "}",
        "",
    ]
    .join("\r\n")
}

fn edit_source() -> String {
    [
        "using UnityEngine;",
        "public class A {",
        "    string s = \"（はい）！\";",
        &format!("    const string Icon = \"{ICON}\";"),
        OVERRIDE_LINE,
        "    int x = 1;",
        "}",
        "",
    ]
    .join("\r\n")
}

/// Strada.MCP's `batch_execute`, reduced to its dispatch and its output shape.
struct Batch(Rc<dyn ITool>);

#[async_trait::async_trait(?Send)]
impl IToolBase for Batch {
    fn name(&self) -> String {
        "batch_execute".to_owned()
    }
    fn description(&self) -> String {
        "Execute multiple tool operations in a single call.".to_owned()
    }
    fn input_schema(&self) -> Object {
        let mut operations = Object::new();
        operations.insert("type", "array");
        let mut properties = Object::new();
        properties.insert("operations", Value::Object(operations));
        let mut schema = Object::new();
        schema.insert("type", "object");
        schema.insert("properties", Value::Object(properties));
        schema.insert("required", Value::Array(vec![Value::from("operations")]));
        schema
    }
    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let mut results = Vec::new();
        let mut failures = 0.0;
        for op in input.get("operations").and_then(Value::as_array).unwrap() {
            let tool = op
                .get("tool")
                .and_then(Value::as_str)
                .unwrap()
                .to_string_lossy();
            let Some(Value::Object(given)) = op.get("input") else {
                panic!("an operation with no input");
            };
            let result = self.0.execute(given.clone(), context.clone()).await?;
            let failed = result.is_error == Some(true);
            let mut outcome = Object::new();
            outcome.insert("tool", tool.as_str());
            outcome.insert("success", !failed);
            outcome.insert("content", result.content.clone());
            if failed {
                outcome.insert("error", result.content);
                failures += 1.0;
            }
            outcome.insert("durationMs", 0.0);
            results.push(Value::Object(outcome));
        }
        let count = results.len() as f64;
        let mut document = Object::new();
        document.insert("results", Value::Array(results));
        document.insert("totalDurationMs", 0.0);
        document.insert("stopped", false);
        document.insert("successCount", count - failures);
        document.insert("failureCount", failures);
        Ok(ToolExecutionResult {
            content: JsString::from(
                json::stringify_pretty(&Value::Object(document), "  ").unwrap(),
            ),
            is_error: (failures > 0.0).then_some(true),
            metadata: None,
        })
    }
}

impl ITool for Batch {}

async fn run_batch(paths: &[&str]) -> ToolResult {
    let dir = project(&batch_source());
    let read: Rc<dyn ITool> = Rc::new(FileReadTool);
    let tools: Vec<Rc<dyn ITool>> = vec![read.clone(), Rc::new(Batch(read))];
    let orch = orchestrator(tools, &dir.path());
    let operations = paths
        .iter()
        .map(|path| operation("file_read", Some(path), None))
        .collect();
    let mut input = Object::new();
    input.insert("operations", Value::Array(operations));
    input.insert("stopOnError", false);
    let calls = vec![call_of("tc-batch", "batch_execute", Value::Object(input))];
    let mut results = execute(&orch, "chat-batch", calls.clone()).await;
    if results[0].is_error == Some(true) {
        let archived = ARCHIVE.with(|dir| std::fs::read_dir(dir.path()).unwrap().count());
        assert_eq!(archived, 1, "the failure is kept in the test's own folder");
    }
    // What the agent loop does next: error recovery may append guidance.
    let mut planner = TaskPlanner::new(TaskPlannerOptions::default());
    let mut verification = SelfVerification::new();
    let mut conformance = guard();
    track(
        "chat-batch",
        &calls,
        &mut results,
        &mut planner,
        &mut verification,
        &mut conformance,
        &mut ErrorRecoveryEngine::new(),
    );
    orch.dispose();
    results.remove(0)
}

/// The results of the batch document at the head of the text, without any appended guidance.
fn batch_results(content: &str) -> Vec<Value> {
    let end = content.rfind("\n}").unwrap() + 2;
    let document = json::parse(content.get(..end).unwrap()).unwrap();
    document
        .get("results")
        .and_then(Value::as_array)
        .unwrap()
        .to_vec()
}

/// The source lines as the model reads them back out of a numbered `file_read` result.
fn shown_lines(read: &str) -> Vec<String> {
    read.split('\n')
        .filter_map(|line| {
            let (number, rest) = line.split_once(" | ")?;
            let number = number.trim_start();
            (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
                .then(|| rest.to_owned())
        })
        .collect()
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy()
}

fn lines(source: &str) -> Vec<String> {
    source.split('\n').map(str::to_owned).collect()
}

#[test]
fn file_read_inside_batch_execute_shows_the_file_as_it_is_on_disk() {
    run(async {
        let result = run_batch(&["A.cs"]).await;
        assert_ne!(result.is_error, Some(true));
        let results = batch_results(&result.content.to_string_lossy());
        assert_eq!(results[0].get("success"), Some(&Value::Bool(true)));
        assert_eq!(
            shown_lines(&text(&results[0], "content")),
            lines(&batch_source())
        );
    });
}

#[test]
fn file_read_inside_batch_execute_still_shows_it_when_another_operation_failed() {
    run(async {
        let result = run_batch(&["Missing.cs", "A.cs"]).await;
        assert_eq!(result.is_error, Some(true));
        let content = result.content.to_string_lossy();
        assert!(content.contains("[ERROR RECOVERY"));
        let results = batch_results(&content);
        assert_eq!(results[0].get("success"), Some(&Value::Bool(false)));
        assert_eq!(
            shown_lines(&text(&results[1], "content")),
            lines(&batch_source())
        );
    });
}

/// One call of a real file tool over a project holding the CRLF source.
async fn one(orch: &Rc<Orchestrator>, name: &str, input: &[(&str, &str)]) -> ToolResult {
    let calls = vec![call_of(&format!("tc-{name}"), name, object(input))];
    execute(orch, "chat-fidelity", calls).await.remove(0)
}

fn with_project(test: impl AsyncFnOnce(Rc<Orchestrator>, sb_replay::TempDir) + 'static) {
    run(async move {
        let dir = project(&edit_source());
        let tools: Vec<Rc<dyn ITool>> = vec![
            Rc::new(FileReadTool),
            Rc::new(FileEditTool),
            Rc::new(GrepSearchTool::new(None)),
        ];
        let orch = orchestrator(tools, &dir.path());
        test(orch, dir).await;
    });
}

#[test]
fn file_read_keeps_line_endings_full_width_text_base64_and_csharp_that_reads_like_a_directive() {
    with_project(async |orch, _dir| {
        let read = one(&orch, "file_read", &[("path", "A.cs")]).await;
        assert_ne!(read.is_error, Some(true));
        let content = read.content.to_string_lossy();
        assert!(!content.contains("[base64:"));
        assert!(!content.contains("[filtered:"));
        assert_eq!(shown_lines(&content), lines(&edit_source()));
    });
}

#[test]
fn grep_search_hits_keep_the_matched_lines_text() {
    with_project(async |orch, _dir| {
        let hits = one(
            &orch,
            "grep_search",
            &[
                ("pattern", "Icon|はい|override"),
                ("file_pattern", "**/*.cs"),
            ],
        )
        .await;
        let content = hits.content.to_string_lossy();
        assert!(content.contains(&format!("const string Icon = \"{ICON}\";")));
        assert!(content.contains("string s = \"（はい）！\";"));
        assert!(content.contains(OVERRIDE_LINE.trim()));
    });
}

#[test]
fn a_multi_line_edit_copied_from_that_read_lands_and_the_file_keeps_crlf() {
    with_project(async |orch, dir| {
        let read = one(&orch, "file_read", &[("path", "A.cs")]).await;
        // A model copies the lines it saw and joins them with \n.
        let seen: Vec<String> = shown_lines(&read.content.to_string_lossy())
            .iter()
            .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
            .collect();
        let old_string = seen[1..6].join("\n");
        let new_string = old_string.replace("int x = 1;", "int x = 2;");

        let edit = one(
            &orch,
            "file_edit",
            &[
                ("path", "A.cs"),
                ("old_string", &old_string),
                ("new_string", &new_string),
            ],
        )
        .await;

        let content = edit.content.to_string_lossy();
        assert!(!content.contains("old_string not found"), "{content}");
        assert_ne!(edit.is_error, Some(true));
        let on_disk = std::fs::read_to_string(dir.join("A.cs")).unwrap();
        assert_eq!(on_disk, edit_source().replace("int x = 1;", "int x = 2;"));
    });
}
