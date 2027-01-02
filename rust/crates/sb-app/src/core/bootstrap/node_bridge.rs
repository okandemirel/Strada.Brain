//! `createSupervisorExecuteNodeBridge` (`core/bootstrap.ts`): a supervisor node run as a
//! delegated worker.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_agent::agents::orchestrator::{Offer, Orchestrator};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::agents::supervisor::supervisor_types::{
    NodeWorkspaces, OnWorkerUsage, WorkerRunMode, WorkerRunResult, WorkerRunStatus,
    WorkerUsageEvent, WorkspacePolicy,
};
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::{ProgressNarrative, WorkspaceEvent};
use sb_contracts::goals::types::GoalStatus;
use sb_contracts::supervisor::supervisor_types::{
    FileChange, FileChangeAction, NodeResult, NodeStatus, SupervisorContext,
};
use sb_contracts::tasks::orchestrator_contract::{IOrchestrator, ProgressSink};
use sb_contracts::tasks::types::{GoalContext, SupervisorMode, TaskWorkspacePolicy};
use sb_goals::supervisor::supervisor_types::TaggedGoalNode;
use sb_goals::tasks::progress_signals::{ProgressLanguage, build_task_progress_summary};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::jsre::{RegExp, match_all};
use sb_log::Meta;
use sb_log::logger::get_logger_safe;
use sb_nodehost::core::strada_mcp_lease_bridge::{TracedCall, leased_bridge_refusal};
use sb_orchestrate::supervisor::node_scope::{supervisor_node_run_id, with_node_scope};
use sb_orchestrate::supervisor::required_evidence::{
    EvidenceShortfall, TraceCall, describe_evidence_shortfall, missing_required_evidence,
};
use sb_prompt::agents::orchestrator_text_utils::identity::resolve_conversation_scope;
use sb_rt::{AbortSignal, Task, start};
use sb_tasks::tasks::background_executor::{BackgroundExecutor, WorkerRunOutput, WorkerRunParams};
use sb_tasks::tasks::terminal_message::tagged_terminal_message;
use sb_values::agents::autonomy::terminal_key::TerminalKey;
use sb_values::agents::autonomy::terminal_outcome::{RunStatus, terminal_key_of};
use sb_values::common::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};

use super::host_orchestrator::HostOrchestrator;

/// The orchestrator as the bridge asks it.
pub trait BridgeOrchestrator {
    /// The orchestrator the executor runs the worker with.
    fn handle(&self) -> Rc<dyn IOrchestrator>;
    fn tool_offered_now(&self, _name: &str) -> Offer {
        Offer {
            offered: true,
            reason: None,
        }
    }
    fn offered_tool_names(&self) -> Vec<String> {
        Vec::new()
    }
}

impl BridgeOrchestrator for Rc<Orchestrator> {
    fn handle(&self) -> Rc<dyn IOrchestrator> {
        Rc::new(HostOrchestrator(self.clone()))
    }
    fn tool_offered_now(&self, name: &str) -> Offer {
        Orchestrator::tool_offered_now(self, name)
    }
    fn offered_tool_names(&self) -> Vec<String> {
        Orchestrator::offered_tool_names(self)
    }
}

/// `backgroundExecutor.runWorkerEnvelope`.
pub trait WorkerRunner {
    fn run_worker_envelope(
        &self,
        orchestrator: Rc<dyn IOrchestrator>,
        params: WorkerRunParams,
    ) -> Task<Result<WorkerRunOutput, AppError>>;
}

impl WorkerRunner for Rc<BackgroundExecutor> {
    fn run_worker_envelope(
        &self,
        orchestrator: Rc<dyn IOrchestrator>,
        params: WorkerRunParams,
    ) -> Task<Result<WorkerRunOutput, AppError>> {
        let executor = (**self).clone();
        start(async move { executor.run_worker_envelope(orchestrator, params).await })
    }
}

pub struct NodeBridgeParams {
    pub background_executor: Rc<dyn WorkerRunner>,
    pub orchestrator: Rc<dyn BridgeOrchestrator>,
    pub workspace_bus: Option<WorkspaceBus>,
    pub default_channel_type: Option<String>,
}

pub type ExecuteNode = Rc<
    dyn Fn(TaggedGoalNode, SupervisorContext, AbortSignal) -> Task<Result<NodeResult, AppError>>,
>;

pub fn create_supervisor_execute_node_bridge(params: NodeBridgeParams) -> ExecuteNode {
    let params = Rc::new(params);
    Rc::new(move |node, context, signal| {
        let params = params.clone();
        start(async move { Ok(execute(&params, node, context, signal).await) })
    })
}

fn units(text: &JsString) -> &[u16] {
    text.units()
}

fn concat(parts: &[&JsString]) -> JsString {
    JsString::from_units(
        parts
            .iter()
            .flat_map(|part| units(part).iter().copied())
            .collect(),
    )
}

/// The names a task mentions that read like a tool's, each once.
fn named_tools(task: &JsString) -> Vec<String> {
    let source: Vec<u16> = r"\b([a-z][a-z0-9]*_[a-z0-9_]+)\b".encode_utf16().collect();
    let Ok(pattern) = RegExp::new(&source, "g") else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    for found in match_all(task.units(), &pattern).unwrap_or_default() {
        if let Some(Some((start, end))) = found.captures.get(1)
            && let Some(units) = task.units().get(*start..*end)
        {
            let name = String::from_utf16_lossy(units);
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// `String(err)`.
fn thrown(error: &AppError) -> JsString {
    JsString::from(match (error.name.is_empty(), error.message.is_empty()) {
        (true, _) => error.message.clone(),
        (false, true) => error.name.clone(),
        (false, false) => format!("{}: {}", error.name, error.message),
    })
}

fn prompt_with_tools(params: &NodeBridgeParams, task: &JsString, prompt: JsString) -> JsString {
    let missing: Vec<(String, Offer)> = named_tools(task)
        .into_iter()
        .map(|name| {
            let offer = params.orchestrator.tool_offered_now(&name);
            (name, offer)
        })
        .filter(|(_, offer)| !offer.offered)
        .collect();
    if missing.is_empty() {
        return prompt;
    }
    let offered = params.orchestrator.offered_tool_names();
    let lines: Vec<String> = missing
        .iter()
        .take(6)
        .map(|(name, offer)| {
            let tokens: Vec<&str> = name
                .split('_')
                .filter(|w| w.chars().count() > 2 && *w != "unity")
                .collect();
            let kin: Vec<&str> = offered
                .iter()
                .filter(|o| *o != name && tokens.iter().any(|w| o.contains(w)))
                .take(6)
                .map(String::as_str)
                .collect();
            let reason = offer.reason.as_deref().unwrap_or("not offered in this run");
            let tail = if kin.is_empty() {
                " Nothing offered here does this.".to_owned()
            } else {
                format!(" Offered here for similar work: {}.", kin.join(", "))
            };
            format!("- {name}: {reason}.{tail}")
        })
        .collect();
    let block = format!(
        "\n\nTOOLS THIS RUN DOES NOT HAVE (named in the task above):\n{}\nDo the work with what you have, or state plainly in your report which part could not be done and why. Do not claim work you could not perform.",
        lines.join("\n")
    );
    concat(&[&prompt, &JsString::from(block)])
}

/// The trace as the node's tool results. A row's id is `t.toolCallId?.trim() || `trace-${i}``,
/// which throws on an id that is neither a text nor nullish.
fn tool_results(worker: Option<&WorkerRunResult>) -> Result<Vec<ToolResult>, AppError> {
    let trace = worker.map(|w| w.tool_trace.as_slice()).unwrap_or_default();
    trace
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let metadata = (!t.tool_name.is_empty()).then(|| {
                let mut out = Object::new();
                out.insert("toolName", Value::from(t.tool_name.as_str()));
                out
            });
            let id = match &t.tool_call_id {
                Some(Value::String(text)) => sb_js::trim(&text.to_string_lossy()).to_owned(),
                None | Some(Value::Null | Value::Undefined) => String::new(),
                Some(_) => {
                    return Err(AppError::new("t.toolCallId?.trim is not a function"));
                }
            };
            let id = if id.is_empty() {
                format!("trace-{i}")
            } else {
                id
            };
            Ok(ToolResult {
                tool_call_id: Value::from(id.as_str()),
                content: t.summary.clone(),
                is_error: Some(!t.success),
                metadata,
            })
        })
        .collect()
}

fn artifacts(worker: Option<&WorkerRunResult>) -> Vec<FileChange> {
    worker
        .map(|w| w.touched_files.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|path| FileChange {
            path: path.clone(),
            action: FileChangeAction::Modify,
        })
        .collect()
}

fn shortfall_value(shortfall: &EvidenceShortfall) -> Value {
    let argument = |key: &str, value: &JsString| {
        let mut out = Object::new();
        out.insert("key", Value::from(key));
        out.insert("value", Value::String(value.clone()));
        Value::Object(out)
    };
    let mut out = Object::new();
    out.insert("tool", Value::from(shortfall.tool.as_str()));
    out.insert("attempts", shortfall.attempts);
    if let Some(named) = &shortfall.argument {
        out.insert("argument", argument(&named.key, &named.value));
    }
    if let Some(all) = &shortfall.combination {
        out.insert(
            "combination",
            Value::Array(all.iter().map(|a| argument(&a.key, &a.value)).collect()),
        );
    }
    Value::Object(out)
}

struct Narrative {
    last: RefCell<JsString>,
    at: Cell<f64>,
}

async fn execute(
    params: &NodeBridgeParams,
    node: TaggedGoalNode,
    context: SupervisorContext,
    signal: AbortSignal,
) -> NodeResult {
    let envelope = &context.envelope;
    let node_id = node.id.to_string();
    let task_run_id =
        supervisor_node_run_id(envelope.task_run_id.as_deref(), &envelope.chat_id, &node_id);
    let started_at = sb_rt::date_now();
    // The worker's usage, priced as the ledger receives it: what the node cost.
    let cost = Rc::new(Cell::new(0.0));
    let on_usage: OnWorkerUsage = {
        let cost = cost.clone();
        let outer = envelope.on_usage.clone();
        Rc::new(move |usage: WorkerUsageEvent| {
            let priced = CacheableTokenUsage {
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cache_creation_input_tokens: usage.cache_creation_input_tokens,
                cache_read_input_tokens: usage.cache_read_input_tokens,
                model: usage.model.clone(),
            };
            cost.set(cost.get() + estimate_cost_with_cache(&priced, &usage.provider));
            match &outer {
                Some(outer) => outer(usage),
                None => Ok(()),
            }
        })
    };

    match attempt(params, &node, &context, signal, &task_run_id, on_usage).await {
        Ok(mut result) => {
            result.cost = cost.get();
            result.duration = sb_rt::date_now() - started_at;
            result
        }
        Err(error) => NodeResult {
            node_id,
            status: NodeStatus::Failed,
            output: thrown(&error),
            blocked_reason: None,
            artifacts: Vec::new(),
            tool_results: Vec::new(),
            provider: node
                .assigned_provider
                .clone()
                .unwrap_or_else(|| "unknown".to_owned()),
            model: node
                .assigned_model
                .clone()
                .unwrap_or_else(|| "unknown".to_owned()),
            cost: cost.get(),
            duration: sb_rt::date_now() - started_at,
            // Marked as infrastructure's so a gate can tell it from the worker's own error.
            terminal_key: Some(TerminalKey::Error),
            infrastructure_fault: Some(true),
        },
    }
}

async fn attempt(
    params: &NodeBridgeParams,
    node: &TaggedGoalNode,
    context: &SupervisorContext,
    signal: AbortSignal,
    task_run_id: &str,
    on_usage: OnWorkerUsage,
) -> Result<NodeResult, AppError> {
    let envelope = &context.envelope;
    let node_id = node.id.to_string();
    let goal_root = context
        .goal_tree
        .as_ref()
        .map(|tree| tree.root_id.to_string());

    // What the upstream results this node depends on were.
    let mut prompt = node.task.clone();
    if let Some(tree) = &context.goal_tree
        && !node.depends_on.is_empty()
    {
        let mut lines: Vec<JsString> = Vec::new();
        for dependency in &node.depends_on {
            let done = tree.nodes.get(dependency).filter(|d| {
                d.status == GoalStatus::Completed
                    && d.result.as_ref().is_some_and(|r| !r.is_empty())
            });
            if let Some(done) = done
                && let Some(result) = &done.result
            {
                lines.push(concat(&[
                    &JsString::from("- "),
                    &done.task,
                    &JsString::from("\n  Result: "),
                    &result.slice(0, Some(600)),
                ]));
            }
        }
        if !lines.is_empty() {
            let newline = JsString::from("\n");
            let mut joined = concat(&[
                &node.task,
                &JsString::from(
                    "\n\n## Completed dependencies (build on these; do not redo them)\n",
                ),
            ]);
            for (i, line) in lines.iter().enumerate() {
                if i > 0 {
                    joined = concat(&[&joined, &newline]);
                }
                joined = concat(&[&joined, line]);
            }
            prompt = joined;
        }
    }
    // Task, dependencies, scope, budget.
    let scoped = with_node_scope(&prompt);
    let with_budget = match node.time_budget_notice.as_ref().filter(|n| !n.is_empty()) {
        Some(notice) => concat(&[&scoped, &JsString::from("\n\n"), notice]),
        None => scoped,
    };
    let prompt = prompt_with_tools(params, &node.task, with_budget);

    let narrative = Rc::new(Narrative {
        last: RefCell::new(JsString::new()),
        at: Cell::new(0.0),
    });
    let on_progress: ProgressSink = {
        let liveness = context.on_liveness.clone();
        let bus = params.workspace_bus.clone();
        let task = node.task.clone();
        let node_id = node_id.clone();
        Rc::new(move |update| {
            // Every worker event is the parent task's liveness.
            if let Some(liveness) = &liveness {
                liveness();
            }
            let text = build_task_progress_summary(
                &task,
                &task,
                Some(&update),
                ProgressLanguage::En,
                None,
            );
            let now = sb_rt::date_now();
            let Some(bus) = &bus else { return };
            if text.is_empty()
                || (text == *narrative.last.borrow() && now - narrative.at.get() < 1500.0)
            {
                return;
            }
            narrative.last.replace(text.clone());
            narrative.at.set(now);
            let turkish = text.units().starts_with(JsString::from("Aşama:").units());
            bus.emit(&WorkspaceEvent::ProgressNarrative(ProgressNarrative {
                node_id: Some(node_id.clone()),
                conversation_id: None,
                lang: if turkish { "tr" } else { "en" }.to_owned(),
                narrative: text,
                milestone: None,
            }));
        })
    };

    let run = WorkerRunParams {
        mode: WorkerRunMode::Delegated,
        prompt,
        signal,
        on_progress,
        chat_id: envelope.chat_id.clone(),
        task_run_id: task_run_id.to_owned(),
        channel_type: envelope
            .channel_type
            .clone()
            .or_else(|| params.default_channel_type.clone())
            .unwrap_or_else(|| "cli".to_owned()),
        conversation_id: envelope.conversation_id.clone(),
        user_id: envelope.user_id.clone(),
        assigned_provider: node.assigned_provider.clone(),
        assigned_model: node.assigned_model.clone(),
        attachments: envelope.attachments.clone(),
        user_content: envelope.user_content.clone().map(Some),
        on_usage: Some(on_usage),
        // Per-node workspaces: the node is given no lease, and the executor mints it one off
        // the project root.
        workspace_lease: match envelope.node_workspaces {
            Some(NodeWorkspaces::PerNode) => None,
            _ => envelope.workspace_lease.clone(),
        },
        workspace_source_root: None,
        workspace_policy: envelope.workspace_policy.map(|policy| match policy {
            WorkspacePolicy::None => TaskWorkspacePolicy::None,
        }),
        supervisor_mode: Some(SupervisorMode::Off),
        goal_context: goal_root
            .filter(|root| !root.is_empty())
            .map(|root_id| GoalContext {
                root_id,
                node_id: node_id.clone(),
            }),
        monitor_scope: Some(resolve_conversation_scope(
            &envelope.chat_id,
            envelope.conversation_id.as_deref(),
        )),
        child_budget: context.node_budget.clone(),
    };

    let mut result = params
        .background_executor
        .run_worker_envelope(params.orchestrator.handle(), run)
        .await?;

    let worker = result.worker_result.clone();
    let worker = worker.as_ref();
    // How the run ended rides on every return below.
    let terminal_key = worker.map(|w| {
        let status = match w.status {
            WorkerRunStatus::Completed => RunStatus::Completed,
            WorkerRunStatus::Failed => RunStatus::Failed,
            WorkerRunStatus::Blocked => RunStatus::Blocked,
        };
        let reason = w.reason.as_ref().map(JsString::to_string_lossy);
        terminal_key_of(reason.as_deref(), Some(status), None)
    });
    let traced_results = tool_results(worker)?;
    let base = |status, output, blocked_reason| NodeResult {
        node_id: node_id.clone(),
        status,
        output,
        blocked_reason,
        artifacts: artifacts(worker),
        tool_results: traced_results.clone(),
        provider: worker
            .map(|w| w.provider.clone())
            .or_else(|| node.assigned_provider.clone())
            .unwrap_or_else(|| "unknown".to_owned()),
        model: worker
            .and_then(|w| w.model.clone())
            .or_else(|| node.assigned_model.clone())
            .unwrap_or_else(|| "unknown".to_owned()),
        cost: 0.0,
        duration: 0.0,
        terminal_key,
        infrastructure_fault: None,
    };

    // Evidence the task demanded by name.
    if let Some(done) = worker.filter(|w| w.status == WorkerRunStatus::Completed) {
        let trace: Vec<TraceCall<'_>> = done
            .tool_trace
            .iter()
            .map(|t| TraceCall {
                tool_name: &t.tool_name,
                success: t.success,
                args: t.args.as_ref(),
            })
            .collect();
        let all = missing_required_evidence(&node.task, &trace);
        let summaries: Vec<String> = done
            .tool_trace
            .iter()
            .map(|t| t.summary.to_string_lossy())
            .collect();
        let traced: Vec<TracedCall<'_>> = done
            .tool_trace
            .iter()
            .zip(&summaries)
            .map(|(t, summary)| TracedCall {
                tool_name: &t.tool_name,
                success: t.success,
                summary: Some(summary),
            })
            .collect();
        // A tool the run was never offered cannot be evidence for anyone.
        let mut unavailable: Vec<String> = Vec::new();
        let shortfalls: Vec<EvidenceShortfall> = all
            .into_iter()
            .filter(|shortfall| {
                let reason = match leased_bridge_refusal(&shortfall.tool, &traced) {
                    Some(reason) => Some(reason.to_owned()),
                    None => {
                        let offer = params.orchestrator.tool_offered_now(&shortfall.tool);
                        if offer.offered {
                            return true;
                        }
                        offer.reason
                    }
                };
                unavailable.push(format!(
                    "{} ({})",
                    shortfall.tool,
                    reason.as_deref().unwrap_or("not offered to this run")
                ));
                false
            })
            .collect();
        if !unavailable.is_empty() {
            let mut fields = Meta::new();
            fields.insert("nodeId", Value::from(node_id.as_str()));
            fields.insert(
                "unavailable",
                Value::Array(
                    unavailable
                        .iter()
                        .map(|u| Value::from(u.as_str()))
                        .collect(),
                ),
            );
            let _ = get_logger_safe().warn(
                "Required evidence names tools this run cannot call — reported as a gap, not a rejection",
                Some(fields),
            );
            // A stable first line: the campaign's delivery gate reads it out of the report.
            let gap = format!(
                "EVIDENCE UNAVAILABLE — no tool for it in this run: {}. That work is NOT done and nothing in this report should be read as proof of it.\n\n",
                unavailable.join("; ")
            );
            result.output = concat(&[&JsString::from(gap), &result.output]);
        }
        if !shortfalls.is_empty() {
            let reason = describe_evidence_shortfall(&shortfalls);
            let mut fields = Meta::new();
            fields.insert("nodeId", Value::from(node_id.as_str()));
            fields.insert(
                "shortfalls",
                Value::Array(shortfalls.iter().map(shortfall_value).collect()),
            );
            let _ = get_logger_safe().warn(
                "Node rejected: required tool evidence missing",
                Some(fields),
            );
            let output = concat(&[
                &reason,
                &JsString::from("\n\nWorker report: "),
                &result.output.slice(0, Some(1500)),
            ]);
            return Ok(base(NodeStatus::Failed, output, None));
        }
    }

    let stopped = worker.map(|w| w.status);
    if let Some(stopped @ (WorkerRunStatus::Blocked | WorkerRunStatus::Failed)) = stopped {
        // The worker's words, not the runner's tag for how the run ended.
        let fallback = JsString::from(format!("Worker {}", stopped.as_str()));
        let said = tagged_terminal_message(
            worker.and_then(|w| w.reason.as_ref()),
            Some(&result.output),
            &fallback,
        );
        let blocked =
            (stopped == WorkerRunStatus::Blocked && !said.is_empty()).then(|| said.clone());
        return Ok(base(NodeStatus::Failed, said, blocked));
    }

    Ok(base(NodeStatus::Ok, result.output, None))
}
