//! `agents/multi/delegation/delegation-tool.test.ts`.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationMode, DelegationRequest, DelegationResult, DelegationResultMetadata,
    DelegationTypeConfig, ModelTier,
};
use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunResult, WorkerRunStatus};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolCategory, ToolContext, ToolExecutionResult, ToolRiskLevel,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value, parse};
use sb_orchestrate::agents::multi::delegation::delegation_tool::{
    DelegationParent, DelegationTool, Delegator, create_delegation_tools,
};

/// The mock manager: `delegate` answers with the value set and keeps what it was asked.
/// `Delegator` has no `delegateAsync` (W8-15), so no tool can call one.
#[derive(Default)]
struct MockManager {
    calls: RefCell<Vec<DelegationRequest>>,
    answer: RefCell<Option<Result<DelegationResult, AppError>>>,
}

impl MockManager {
    fn resolves(&self, result: DelegationResult) {
        *self.answer.borrow_mut() = Some(Ok(result));
    }

    fn rejects(&self, message: &str) {
        *self.answer.borrow_mut() = Some(Err(AppError::new(message)));
    }

    fn call(&self, index: usize) -> DelegationRequest {
        self.calls.borrow().get(index).unwrap().clone()
    }

    fn count(&self) -> usize {
        self.calls.borrow().len()
    }
}

impl Delegator for MockManager {
    fn delegate(
        self: Rc<Self>,
        request: DelegationRequest,
    ) -> LocalFuture<'static, Result<DelegationResult, AppError>> {
        self.calls.borrow_mut().push(request);
        let answer = self.answer.borrow().clone().unwrap();
        Box::pin(async move { answer })
    }
}

const PARENT: &str = "parent-agent-001";
const DEPTH: f64 = 0.0;

fn type_config(name: &str, tier: ModelTier, timeout_ms: f64, max: f64) -> DelegationTypeConfig {
    DelegationTypeConfig {
        name: name.to_owned(),
        tier,
        timeout_ms,
        max_iterations: max,
        system_prompt: None,
    }
}

fn code_review() -> DelegationTypeConfig {
    type_config("code_review", ModelTier::Cheap, 60_000.0, 10.0)
}

fn analysis_with_prompt() -> DelegationTypeConfig {
    DelegationTypeConfig {
        system_prompt: Some("You are an expert code analyst.".into()),
        ..type_config("analysis", ModelTier::Standard, 90_000.0, 15.0)
    }
}

fn types() -> Vec<DelegationTypeConfig> {
    vec![
        code_review(),
        type_config("analysis", ModelTier::Standard, 90_000.0, 15.0),
    ]
}

fn context() -> ToolContext {
    ToolContext {
        project_path: "/test/project".to_owned(),
        working_directory: "/test/project".to_owned(),
        read_only: false,
        user_id: Some("user-1".to_owned()),
        chat_id: Some("chat-1".to_owned()),
        session_id: Some("session-1".to_owned()),
        ..ToolContext::default()
    }
}

fn delegation_result() -> DelegationResult {
    DelegationResult {
        content: "Code review completed. Found 3 issues.".into(),
        worker_result: None,
        metadata: DelegationResultMetadata {
            model: "deepseek-chat".to_owned(),
            tier: ModelTier::Cheap,
            cost_usd: 0.002,
            duration_ms: 5000.0,
            tools_used: vec!["read_file".to_owned(), "search_code".to_owned()],
            escalated: false,
            escalated_from: None,
            commit: None,
        },
    }
}

fn blocked_worker() -> WorkerRunResult {
    WorkerRunResult {
        status: WorkerRunStatus::Blocked,
        final_summary: "".into(),
        visible_response: "".into(),
        provider: String::new(),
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
    }
}

fn parent() -> DelegationParent {
    DelegationParent::Id(PARENT.to_owned())
}

fn tool_of(config: DelegationTypeConfig, manager: &Rc<MockManager>) -> DelegationTool {
    DelegationTool::new(config, manager.clone(), parent(), DEPTH)
}

fn setup() -> (Rc<MockManager>, DelegationTool) {
    let manager = Rc::new(MockManager::default());
    let tool = tool_of(code_review(), &manager);
    (manager, tool)
}

fn tools_at(manager: &Rc<MockManager>, depth: f64, max: f64) -> Vec<Rc<DelegationTool>> {
    let manager: Rc<dyn Delegator> = manager.clone();
    create_delegation_tools(&types(), &manager, &parent(), depth, max)
}

fn input(json: &str) -> Object {
    parse(json).unwrap().as_object().unwrap().clone()
}

/// Runs `tool.execute` with the manager's mock set up by the caller.
fn execute(tool: DelegationTool, json: &'static str) -> ToolExecutionResult {
    let out: Rc<RefCell<Option<ToolExecutionResult>>> = Rc::default();
    let kept = out.clone();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let result = tool.execute(input(json), context()).await.unwrap();
        *kept.borrow_mut() = Some(result);
    })
    .unwrap();
    out.borrow_mut().take().unwrap()
}

fn meta(result: &ToolExecutionResult, key: &str) -> Option<String> {
    result
        .metadata
        .as_ref()
        .unwrap()
        .extra
        .get(key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

fn property_type(schema: &Object, name: &str) -> Option<String> {
    schema
        .get("properties")?
        .get(name)?
        .get("type")?
        .as_str()
        .map(JsString::to_string_lossy)
}

// describe: DelegationTool > name and description

#[test]
fn name_is_delegate_type_name() {
    let (_, tool) = setup();
    assert_eq!(tool.name(), "delegate_code_review");
}

#[test]
fn description_is_auto_generated_from_type_name_when_no_custom_system_prompt() {
    let (_, tool) = setup();
    assert!(tool.description().contains("code review"));
}

#[test]
fn description_uses_system_prompt_when_provided() {
    let (manager, _) = setup();
    let tool = tool_of(analysis_with_prompt(), &manager);
    assert_eq!(tool.description(), "You are an expert code analyst.");
}

// describe: DelegationTool > inputSchema

#[test]
fn has_required_task_field_of_type_string() {
    let (_, tool) = setup();
    let schema = tool.input_schema();
    assert_eq!(schema.get("type"), Some(&Value::from("object")));
    assert_eq!(property_type(&schema, "task").as_deref(), Some("string"));
    let required = schema.get("required").and_then(Value::as_array).unwrap();
    assert!(required.contains(&Value::from("task")));
}

#[test]
fn has_optional_context_field_of_type_string() {
    let (_, tool) = setup();
    let schema = tool.input_schema();
    assert_eq!(property_type(&schema, "context").as_deref(), Some("string"));
}

#[test]
fn offers_no_async_mode_a_detached_sub_agents_result_never_reached_the_parent() {
    let (_, tool) = setup();
    let schema = tool.input_schema();
    assert!(schema.get("properties").unwrap().get("mode").is_none());
}

// describe: DelegationTool > metadata

#[test]
fn has_category_delegation_and_risk_level_medium() {
    let (_, tool) = setup();
    let metadata = tool.metadata().unwrap();
    assert_eq!(metadata.category, ToolCategory::Delegation);
    assert_eq!(metadata.risk_level, ToolRiskLevel::Medium);
    assert_eq!(metadata.category.as_str(), "delegation");
    assert_eq!(metadata.risk_level.as_str(), "medium");
}

// describe: DelegationTool > execute() sync mode

#[test]
fn calls_delegation_manager_delegate_with_correct_delegation_request() {
    let (manager, tool) = setup();
    manager.resolves(delegation_result());

    execute(
        tool,
        r#"{"task":"Review this code","context":"src/main.ts"}"#,
    );

    assert_eq!(manager.count(), 1);
    let req = manager.call(0);
    assert_eq!(req.r#type, "code_review");
    assert_eq!(req.task.to_string_lossy(), "Review this code");
    assert_eq!(
        req.context.map(|c| c.to_string_lossy()).as_deref(),
        Some("src/main.ts")
    );
    assert_eq!(req.parent_agent_id, PARENT);
    assert_eq!(req.depth, DEPTH);
    assert_eq!(req.mode, DelegationMode::Sync);
    let (got, want) = (req.tool_context, context());
    assert_eq!(got.project_path, want.project_path);
    assert_eq!(got.working_directory, want.working_directory);
    assert_eq!(got.read_only, want.read_only);
    assert_eq!(got.user_id, want.user_id);
    assert_eq!(got.chat_id, want.chat_id);
    assert_eq!(got.session_id, want.session_id);
    assert!(got.source_project_path.is_none() && got.user_authorized_paths.is_none());
    assert!(got.recall_user_id.is_none() && got.channel.is_none());
    assert!(got.signal.is_none() && got.parent_run.is_none());
}

#[test]
fn returns_tool_execution_result_with_delegation_result_content_and_metadata() {
    let (manager, tool) = setup();
    manager.resolves(delegation_result());

    let result = execute(tool, r#"{"task":"Review this code"}"#);

    assert_eq!(
        result.content.to_string_lossy(),
        "Code review completed. Found 3 issues."
    );
    assert!(result.metadata.is_some());
    assert_eq!(
        meta(&result, "delegationType").as_deref(),
        Some("code_review")
    );
    assert_eq!(meta(&result, "delegationMode").as_deref(), Some("sync"));
    assert_eq!(meta(&result, "model").as_deref(), Some("deepseek-chat"));
    assert_eq!(meta(&result, "tier").as_deref(), Some("cheap"));
}

#[test]
fn defaults_to_sync_mode_when_mode_not_specified() {
    let (manager, tool) = setup();
    manager.resolves(delegation_result());

    execute(tool, r#"{"task":"Review this code"}"#);

    assert_eq!(manager.call(0).mode, DelegationMode::Sync);
}

// describe: DelegationTool > execute() with a blocked sub-agent

#[test]
fn returns_an_error_the_parent_cannot_read_as_finished_work() {
    let (manager, tool) = setup();
    manager.resolves(DelegationResult {
        content: "Task stuck: budget exhausted".into(),
        worker_result: Some(blocked_worker()),
        ..delegation_result()
    });

    let result = execute(tool, r#"{"task":"Review this code"}"#);

    assert_eq!(result.is_error, Some(true));
    assert_eq!(
        result.content.to_string_lossy(),
        "BLOCKED: Task stuck: budget exhausted"
    );
}

// describe: DelegationTool > execute() with a requested async mode

#[test]
fn runs_the_delegation_synchronously_and_returns_its_result_to_the_parent() {
    let (manager, tool) = setup();
    manager.resolves(delegation_result());

    let result = execute(tool, r#"{"task":"Analyze this file","mode":"async"}"#);

    assert_eq!(manager.count(), 1);
    assert_eq!(manager.call(0).mode, DelegationMode::Sync);
    assert_eq!(
        result.content.to_string_lossy(),
        "Code review completed. Found 3 issues."
    );
    assert_eq!(meta(&result, "delegationMode").as_deref(), Some("sync"));
}

// describe: DelegationTool > execute() error handling

#[test]
fn returns_is_error_true_with_failure_message_on_error() {
    let (manager, tool) = setup();
    manager.rejects("Budget exceeded");

    let result = execute(tool, r#"{"task":"Review this code"}"#);

    assert_eq!(result.is_error, Some(true));
    let content = result.content.to_string_lossy();
    assert!(content.contains("Sub-agent failed"));
    assert!(content.contains("Budget exceeded"));
}

// describe: createDelegationTools

#[test]
fn returns_array_of_delegation_tool_instances_from_config_types() {
    let manager = Rc::new(MockManager::default());
    let tools = tools_at(&manager, 0.0, 2.0);

    assert_eq!(tools.len(), 2);
    assert_eq!(tools.first().unwrap().name(), "delegate_code_review");
    assert_eq!(tools.get(1).unwrap().name(), "delegate_analysis");
}

#[test]
fn at_max_depth_returns_empty_array() {
    let manager = Rc::new(MockManager::default());
    assert_eq!(tools_at(&manager, 2.0, 2.0).len(), 0);
}

#[test]
fn at_depth_max_depth_returns_tools_with_incremented_depth() {
    let manager = Rc::new(MockManager::default());
    manager.resolves(delegation_result());

    let tools = tools_at(&manager, 0.0, 2.0);
    assert_eq!(tools.len(), 2);

    let first = tools.first().unwrap().clone();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        first
            .execute(input(r#"{"task":"test"}"#), context())
            .await
            .unwrap();
    })
    .unwrap();
    assert_eq!(manager.call(0).depth, 1.0);
}

#[test]
fn at_depth_1_with_max_depth_2_still_returns_tools() {
    let manager = Rc::new(MockManager::default());
    assert_eq!(tools_at(&manager, 1.0, 2.0).len(), 2);
}
