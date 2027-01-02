//! `agents/multi/delegation/delegation-tool.ts`: one `delegate_{type}` tool per delegation
//! type, and the parent ids delegations are booked under.

use std::rc::Rc;

use sb_contracts::agents::multi::agent_types::AgentId;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationMode, DelegationRequest, DelegationResult, DelegationTypeConfig,
};
use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunResult, WorkerRunStatus};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolCategory, ToolContext, ToolExecutionResult, ToolMetadata, ToolResultMetadata,
    ToolRiskLevel,
};
use sb_contracts::agents::tools::tool_interface::{ITool, null_input_error};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, JsString};
use sb_rt::start;

/// What the tools ask of the delegation manager.
pub trait Delegator {
    fn delegate(
        self: Rc<Self>,
        request: DelegationRequest,
    ) -> LocalFuture<'static, Result<DelegationResult, AppError>>;

    /// The same, for a `task` and `context` as a model gave them.
    fn delegate_given(
        self: Rc<Self>,
        request: DelegationRequest,
        _given: GivenText,
    ) -> LocalFuture<'static, Result<DelegationResult, AppError>> {
        self.delegate(request)
    }
}

/// What a `task` or `context` that is not a string does later in the delegation. The request
/// holds their text.
#[derive(Clone, Debug, Default)]
pub struct GivenText {
    /// What classifying the task throws (`prompt.trim()`).
    pub unclassified: Option<AppError>,
    /// What writing the brief throws: the task or the context has no text.
    pub unwritten: Option<AppError>,
    /// The context counts as given, and its text is empty (`[]`).
    pub blank_context: bool,
}

/// Who a delegation is booked and limited under: a fixed agent id, or one resolved per call
/// from the calling tool context.
#[derive(Clone)]
pub enum DelegationParent {
    Id(AgentId),
    PerCall(Rc<dyn Fn(&ToolContext) -> AgentId>),
}

pub fn resolve_delegation_parent(parent: &DelegationParent, context: &ToolContext) -> AgentId {
    match parent {
        DelegationParent::Id(id) => id.clone(),
        DelegationParent::PerCall(resolve) => resolve(context),
    }
}

/// Prefix of the parent ids the root orchestrator's delegations carry, one per chat.
const ROOT_DELEGATION_PARENT_PREFIX: &str = "root-chat:";

/// The root orchestrator's delegations belong to the chat that asked for them.
pub fn root_delegation_parent_id(context: &ToolContext) -> AgentId {
    format!(
        "{ROOT_DELEGATION_PARENT_PREFIX}{}",
        context.chat_id.as_deref().unwrap_or("default")
    )
}

pub fn is_root_delegation_parent_id(agent_id: &str) -> bool {
    agent_id.starts_with(ROOT_DELEGATION_PARENT_PREFIX)
}

/// `${value}`.
pub(crate) fn template(value: &Value) -> Result<JsString, AppError> {
    match value {
        Value::String(s) => Ok(s.clone()),
        other => sb_js::template_string(other, &mut DepthGuard::new(3000))
            .map(JsString::from)
            .map_err(|e| {
                let mut error = AppError::new(e.message);
                error.name = format!("{:?}", e.kind);
                error
            }),
    }
}

/// `prompt.trim()` of a task that is not a string.
fn trim_error(task: Option<&Value>) -> Option<AppError> {
    let message = match task {
        Some(Value::String(_)) => return None,
        None | Some(Value::Undefined) => "Cannot read properties of undefined (reading 'trim')",
        Some(Value::Null) => "Cannot read properties of null (reading 'trim')",
        Some(_) => "prompt.trim is not a function",
    };
    let mut error = AppError::new(message);
    error.name = "TypeError".to_owned();
    Some(error)
}

fn status_text(status: WorkerRunStatus) -> &'static str {
    status.as_str()
}

/// A worker result as the tool result's metadata holds it (`worker_result_from_value` reads it
/// back).
pub(crate) fn worker_result_value(worker: &WorkerRunResult) -> Value {
    let strings = |list: &[String]| -> Value {
        Value::Array(list.iter().map(|s| Value::from(s.as_str())).collect())
    };
    let put = |object: &mut Object, key: &str, value: Option<Value>| {
        if let Some(value) = value {
            object.insert(key, value);
        }
    };
    let mut out = Object::new();
    out.insert("status", status_text(worker.status));
    out.insert("finalSummary", worker.final_summary.clone());
    out.insert("visibleResponse", worker.visible_response.clone());
    out.insert("provider", worker.provider.as_str());
    put(&mut out, "model", worker.model.clone().map(Value::from));
    out.insert("catalogVersion", worker.catalog_version.as_str());
    out.insert("assignmentVersion", worker.assignment_version);
    put(
        &mut out,
        "workspaceId",
        worker.workspace_id.clone().map(Value::from),
    );
    out.insert("touchedFiles", strings(&worker.touched_files));
    let trace = worker
        .tool_trace
        .iter()
        .map(|entry| {
            let mut o = Object::new();
            o.insert("toolName", entry.tool_name.as_str());
            put(
                &mut o,
                "toolCallId",
                entry.tool_call_id.clone().map(Value::from),
            );
            o.insert("success", entry.success);
            o.insert("summary", entry.summary.clone());
            o.insert("timestamp", entry.timestamp);
            put(
                &mut o,
                "workspaceId",
                entry.workspace_id.clone().map(Value::from),
            );
            put(&mut o, "args", entry.args.clone().map(Value::from));
            Value::Object(o)
        })
        .collect::<Vec<_>>();
    out.insert("toolTrace", Value::Array(trace));
    let verifications = worker
        .verification_results
        .iter()
        .map(|entry| {
            let mut o = Object::new();
            o.insert("name", entry.name.as_str());
            o.insert("status", entry.status.as_str());
            o.insert("summary", entry.summary.clone());
            Value::Object(o)
        })
        .collect::<Vec<_>>();
    out.insert("verificationResults", Value::Array(verifications));
    let findings = worker
        .review_findings
        .iter()
        .map(|entry| {
            let mut o = Object::new();
            o.insert("source", entry.source.as_str());
            o.insert("severity", entry.severity.as_str());
            o.insert("message", entry.message.clone());
            Value::Object(o)
        })
        .collect::<Vec<_>>();
    out.insert("reviewFindings", Value::Array(findings));
    let artifacts = worker
        .artifacts
        .iter()
        .map(|entry| {
            let mut o = Object::new();
            o.insert("kind", entry.kind.as_str());
            o.insert("summary", entry.summary.clone());
            put(&mut o, "path", entry.path.clone().map(Value::from));
            Value::Object(o)
        })
        .collect::<Vec<_>>();
    out.insert("artifacts", Value::Array(artifacts));
    put(&mut out, "reason", worker.reason.clone().map(Value::from));
    Value::Object(out)
}

/// `{ ...result.metadata, workerResult, delegationType, delegationMode }`; what is
/// `undefined` there is left out.
fn result_metadata(result: &DelegationResult, delegation_type: &str) -> ToolResultMetadata {
    let meta = &result.metadata;
    let strings = |list: &[String]| -> Value {
        Value::Array(list.iter().map(|s| Value::from(s.as_str())).collect())
    };
    let mut extra = Object::new();
    extra.insert("model", meta.model.as_str());
    extra.insert("tier", meta.tier.as_str());
    extra.insert("costUsd", meta.cost_usd);
    extra.insert("durationMs", meta.duration_ms);
    extra.insert("toolsUsed", strings(&meta.tools_used));
    extra.insert("escalated", meta.escalated);
    if let Some(tier) = meta.escalated_from {
        extra.insert("escalatedFrom", tier.as_str());
    }
    if let Some(commit) = &meta.commit {
        let mut o = Object::new();
        o.insert("written", commit.written);
        o.insert("conflicts", strings(&commit.conflicts));
        o.insert("failed", strings(&commit.failed));
        o.insert("removed", strings(&commit.removed));
        let under = commit.quarantined_under.as_deref();
        o.insert("quarantinedUnder", under.map_or(Value::Null, Value::from));
        extra.insert("commit", Value::Object(o));
    }
    if let Some(worker) = &result.worker_result {
        extra.insert("workerResult", worker_result_value(worker));
    }
    extra.insert("delegationType", delegation_type);
    extra.insert("delegationMode", "sync");
    ToolResultMetadata {
        extra,
        ..ToolResultMetadata::default()
    }
}

pub(crate) fn delegation_metadata(name: &str, description: &str) -> ToolMetadata {
    ToolMetadata {
        name: name.to_owned(),
        description: description.to_owned(),
        category: ToolCategory::Delegation,
        risk_level: ToolRiskLevel::Medium,
        is_read_only: false,
        requires_confirmation: false,
        examples: None,
        version: None,
        author: None,
        dependencies: None,
        tags: None,
    }
}

pub(crate) fn object_schema(properties: Object, required: &str) -> Object {
    let mut schema = Object::new();
    schema.insert("type", "object");
    schema.insert("properties", Value::Object(properties));
    schema.insert("required", Value::Array(vec![Value::from(required)]));
    schema
}

pub(crate) fn string_property(description: &str) -> Value {
    let mut property = Object::new();
    property.insert("type", "string");
    property.insert("description", description);
    Value::Object(property)
}

pub struct DelegationTool {
    name: String,
    description: String,
    type_config: DelegationTypeConfig,
    manager: Rc<dyn Delegator>,
    parent: DelegationParent,
    current_depth: f64,
}

impl DelegationTool {
    pub fn new(
        type_config: DelegationTypeConfig,
        manager: Rc<dyn Delegator>,
        parent: DelegationParent,
        current_depth: f64,
    ) -> Self {
        let description = match &type_config.system_prompt {
            Some(prompt) => prompt.to_string_lossy(),
            None => format!(
                "Delegate a {} subtask to a specialized sub-agent. The sub-agent will execute the task and return the result.",
                type_config.name.replace('_', " ")
            ),
        };
        DelegationTool {
            name: format!("delegate_{}", type_config.name),
            description,
            type_config,
            manager,
            parent,
            current_depth,
        }
    }

    async fn run(
        &self,
        input: &Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        // Always synchronous, even when a model still asks for mode "async".
        let mut given = GivenText {
            unclassified: trim_error(input.get("task")),
            ..GivenText::default()
        };
        let mut written = |value: &Value| {
            template(value).unwrap_or_else(|error| {
                given.unwritten.get_or_insert(error);
                JsString::default()
            })
        };
        let task = written(input.get("task").unwrap_or(&Value::Undefined));
        let extra = input
            .get("context")
            .filter(|value| sb_js::json::truthy(value))
            .map(written);
        given.blank_context = extra.as_ref().is_some_and(|text| text.units().is_empty());
        let request = DelegationRequest {
            r#type: self.type_config.name.clone(),
            task,
            context: extra,
            parent_agent_id: resolve_delegation_parent(&self.parent, &context),
            depth: self.current_depth,
            mode: DelegationMode::Sync,
            tool_context: context,
            budget_slice: None,
        };
        let result = start(self.manager.clone().delegate_given(request, given)).await?;
        // A blocked sub-agent stopped short of the task.
        let blocked = result
            .worker_result
            .as_ref()
            .is_some_and(|w| w.status == WorkerRunStatus::Blocked);
        let content = if blocked {
            let mut units: Vec<u16> = "BLOCKED: ".encode_utf16().collect();
            units.extend_from_slice(result.content.units());
            JsString::from_units(units)
        } else {
            result.content.clone()
        };
        Ok(ToolExecutionResult {
            content,
            is_error: blocked.then_some(true),
            metadata: Some(result_metadata(&result, &self.type_config.name)),
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for DelegationTool {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        self.description.clone()
    }

    fn input_schema(&self) -> Object {
        let mut properties = Object::new();
        properties.insert("task", string_property("The task to delegate"));
        properties.insert(
            "context",
            string_property("Additional context for the sub-agent"),
        );
        object_schema(properties, "task")
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        Ok(match self.run(&input, context).await {
            Ok(result) => result,
            Err(error) => failed(&error),
        })
    }
}

fn failed(error: &AppError) -> ToolExecutionResult {
    ToolExecutionResult {
        content: format!("[Sub-agent failed: {}]", error.message).into(),
        is_error: Some(true),
        metadata: None,
    }
}

impl ITool for DelegationTool {
    fn execute_raw(
        &self,
        input: &Value,
        _context: &ToolContext,
    ) -> Option<LocalFuture<'_, Result<ToolExecutionResult, AppError>>> {
        // `input.task` is read inside the `try`, so the failure is an answer.
        matches!(input, Value::Null).then(|| {
            Box::pin(async { Ok(failed(&null_input_error("task"))) }) as LocalFuture<'_, _>
        })
    }

    fn metadata(&self) -> Option<ToolMetadata> {
        Some(delegation_metadata(&self.name, &self.description))
    }
}

/// The delegation tools of `types`; none at the maximum depth.
pub fn create_delegation_tools(
    types: &[DelegationTypeConfig],
    manager: &Rc<dyn Delegator>,
    parent: &DelegationParent,
    current_depth: f64,
    max_depth: f64,
) -> Vec<Rc<DelegationTool>> {
    if current_depth >= max_depth {
        return Vec::new();
    }
    types
        .iter()
        .map(|r#type| {
            Rc::new(DelegationTool::new(
                r#type.clone(),
                manager.clone(),
                parent.clone(),
                current_depth + 1.0,
            ))
        })
        .collect()
}
