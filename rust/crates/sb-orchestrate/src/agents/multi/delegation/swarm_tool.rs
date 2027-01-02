//! `agents/multi/delegation/swarm-tool.ts`: `swarm_tasks`, independent subtasks run
//! concurrently at the manager's own width, with one report.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::agents::multi::agent_types::AgentId;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationMode, DelegationRequest, DelegationResult, DelegationTypeConfig,
};
use sb_contracts::agents::supervisor::supervisor_types::WorkerRunStatus;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult, ToolMetadata,
};
use sb_contracts::agents::tools::tool_interface::{ITool, null_input_error};
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::{Object, Value};
use sb_js::{JsString, js_join};
use sb_rt::{Task, all, start};

use super::delegation_tool::{
    DelegationParent, Delegator, delegation_metadata, object_schema, resolve_delegation_parent,
    string_property, template,
};

const NAME: &str = "swarm_tasks";
const DESCRIPTION: &str = "Run several INDEPENDENT subtasks in parallel across the available sub-agent capacity, \
then return every result together. Use it whenever the next step is a list of chunks that \
do not depend on each other (e.g. implement five unrelated elements, or audit six modules). \
Dependent work must stay sequential — order matters there, and this tool does not guarantee it.";

pub struct SwarmTool {
    types: Vec<DelegationTypeConfig>,
    manager: Rc<dyn Delegator>,
    parent: DelegationParent,
    depth: f64,
    /// Pool width: the manager's own per-parent concurrency limit.
    max_concurrent: f64,
}

/// `String(error)`.
fn error_text(error: &AppError) -> String {
    match (error.name.is_empty(), error.message.is_empty()) {
        (true, _) => error.message.clone(),
        (_, true) => error.name.clone(),
        _ => format!("{}: {}", error.name, error.message),
    }
}

fn concat(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

struct Batch {
    tasks: Vec<(JsString, Object)>,
    member_types: Vec<Option<String>>,
    valid: String,
    parent_agent_id: AgentId,
    depth: f64,
    context: ToolContext,
    slices: Option<Vec<sb_contracts::agent_core::control::budget::BudgetSlice>>,
    manager: Rc<dyn Delegator>,
    next: Cell<usize>,
    results: RefCell<Vec<Option<Result<DelegationResult, AppError>>>>,
}

impl Batch {
    fn set(&self, index: usize, outcome: Result<DelegationResult, AppError>) {
        if let Some(slot) = self.results.borrow_mut().get_mut(index) {
            *slot = Some(outcome);
        }
    }

    /// Fails where the original's runner throws: a type with no text.
    async fn runner(self: Rc<Self>) -> Result<(), AppError> {
        loop {
            let index = self.next.get();
            self.next.set(index + 1);
            let Some((task, spec)) = self.tasks.get(index) else {
                return Ok(());
            };
            // A cancelled run launches no more members.
            if self
                .context
                .signal
                .as_ref()
                .is_some_and(sb_rt::AbortSignal::aborted)
            {
                self.set(
                    index,
                    Err(AppError::new("not started: the run was cancelled")),
                );
                continue;
            }
            let Some(Some(r#type)) = self.member_types.get(index) else {
                let named = template(spec.get("type").unwrap_or(&Value::Undefined))?;
                self.set(
                    index,
                    Err(AppError::new(format!(
                        "not started: unknown delegation type \"{}\" — valid types: {}",
                        named.to_string_lossy(),
                        self.valid
                    ))),
                );
                continue;
            };
            let task = match spec.get("context") {
                Some(value) if sb_js::json::truthy(value) => template(value).map(|context| {
                    concat(&[task.units(), &units("\n\nContext: "), context.units()])
                }),
                _ => Ok(task.clone()),
            };
            let outcome = match task {
                Ok(task) => {
                    let request = DelegationRequest {
                        parent_agent_id: self.parent_agent_id.clone(),
                        r#type: r#type.clone(),
                        task,
                        context: None,
                        depth: self.depth,
                        mode: DelegationMode::Sync,
                        // The sub-agent inherits the caller's authorized paths.
                        tool_context: self.context.clone(),
                        budget_slice: self
                            .slices
                            .as_ref()
                            .and_then(|slices| slices.get(index).copied()),
                    };
                    start(self.manager.clone().delegate(request)).await
                }
                Err(error) => Err(error),
            };
            self.set(index, outcome);
        }
    }
}

/// `Promise.all`: every runner's end, or the first failure while the others run on.
async fn all_runners(runners: Vec<Task<Result<(), AppError>>>) -> Result<(), AppError> {
    let failed: Task<Result<(), AppError>> = Task::pending();
    let ended = runners
        .into_iter()
        .map(|runner| {
            let (ended, failed) = (Task::pending(), failed.clone());
            let end = ended.clone();
            runner.react(move |outcome| match outcome {
                Ok(()) => end.settle(()),
                Err(error) => failed.settle(Err(error.clone())),
            });
            ended
        })
        .collect();
    let finished = failed.clone();
    all(ended).react(move |_| finished.settle(Ok(())));
    failed.await
}

impl SwarmTool {
    pub fn new(
        types: Vec<DelegationTypeConfig>,
        manager: Rc<dyn Delegator>,
        parent: DelegationParent,
        depth: f64,
        max_concurrent: f64,
    ) -> Self {
        SwarmTool {
            types,
            manager,
            parent,
            depth,
            max_concurrent,
        }
    }

    async fn run(
        &self,
        input: &Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let raw: &[Value] = input
            .get("tasks")
            .and_then(Value::as_array)
            .map_or(&[], |list| list);
        let accepted: Vec<(JsString, Object)> = raw
            .iter()
            .filter_map(|entry| {
                let spec = entry.as_object()?;
                let task = spec.get("task")?.as_str()?;
                (!sb_js::trim_units(task.units()).is_empty()).then(|| (task.clone(), spec.clone()))
            })
            .collect();
        let accepted_count = accepted.len();
        let tasks: Vec<(JsString, Object)> = accepted.into_iter().take(12).collect();
        let dropped = accepted_count - tasks.len();
        // Entries with no usable `task` string are counted apart.
        let malformed = raw.len() - accepted_count;

        if tasks.len() < 2 {
            return Ok(ToolExecutionResult {
                content: "swarm_tasks needs at least 2 independent tasks — for a single task use the delegate_* tool directly.".into(),
                is_error: Some(true),
                metadata: None,
            });
        }

        let default_type = self
            .types
            .first()
            .map_or_else(|| "general".to_owned(), |t| t.name.clone());
        // Only a missing type takes the default; a wrong one is refused for that member.
        let member_types: Vec<Option<String>> = tasks
            .iter()
            .map(|(_, spec)| match spec.get("type") {
                None | Some(Value::Null) => Some(default_type.clone()),
                Some(Value::String(name)) if name.units().is_empty() => Some(default_type.clone()),
                Some(Value::String(name)) => self
                    .types
                    .iter()
                    .find(|t| *name == t.name.as_str())
                    .map(|t| t.name.clone()),
                Some(_) => None,
            })
            .collect();
        let count = tasks.len();
        let parent_agent_id = resolve_delegation_parent(&self.parent, &context);

        // A bounded pool: delegate() refuses, and does not queue, past the parent's limit.
        let width = self.max_concurrent.max(1.0);
        let width = if self.max_concurrent.is_nan() {
            0
        } else {
            width.min(count as f64) as usize
        };
        // The members split the calling run's remaining budget up front.
        let slices = context.parent_run.as_ref().map(|run| {
            let budget = run.budget();
            (0..count)
                .map(|_| budget.carve_child(1.0, count as f64))
                .collect()
        });
        let batch = Rc::new(Batch {
            tasks,
            member_types,
            valid: self
                .types
                .iter()
                .map(|t| t.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            parent_agent_id,
            depth: self.depth,
            context,
            slices,
            manager: self.manager.clone(),
            next: Cell::new(0),
            results: RefCell::new((0..count).map(|_| None).collect()),
        });
        let runners = (0..width).map(|_| start(batch.clone().runner())).collect();
        all_runners(runners).await?;

        let mut lines: Vec<JsString> =
            vec![format!("Swarm of {count} sub-agents finished.").into()];
        if dropped > 0 {
            lines.push(format!("NOTE: {dropped} task(s) beyond the limit of 12 were NOT run — resubmit them in another swarm.").into());
        }
        if malformed > 0 {
            lines.push(format!(
                "NOTE: {malformed} of {} submitted entries were NOT run — they had no usable `task` string. Resubmit them with a non-empty `task`.",
                raw.len()
            ).into());
        }
        let mut failures = 0;
        for (index, outcome) in batch.results.borrow().iter().enumerate() {
            // A member no runner took is a hole, which `forEach` steps over.
            let Some(outcome) = outcome else { continue };
            let Some((task, _)) = batch.tasks.get(index) else {
                continue;
            };
            let member = batch
                .member_types
                .get(index)
                .and_then(Option::as_deref)
                .unwrap_or("unknown type");
            let head = concat(&[
                &units(&format!("\n### {}. [{member}] ", index + 1)),
                task.slice(0, Some(80)).units(),
                &units("\n"),
            ]);
            let body = match outcome {
                Ok(result) => {
                    let status = result.worker_result.as_ref().map(|w| w.status);
                    if status.is_some_and(|s| s != WorkerRunStatus::Completed) {
                        failures += 1;
                    }
                    let prefix = match status {
                        Some(WorkerRunStatus::Failed) => "FAILED: ",
                        Some(WorkerRunStatus::Blocked) => "BLOCKED: ",
                        _ => "",
                    };
                    let trimmed =
                        |s: &JsString| JsString::from_units(sb_js::trim_units(s.units()).to_vec());
                    let text = Some(trimmed(&result.content))
                        .filter(|t| !t.units().is_empty())
                        .or_else(|| {
                            result
                                .worker_result
                                .as_ref()
                                .map(|w| trimmed(&w.final_summary))
                                .filter(|t| !t.units().is_empty())
                        })
                        .unwrap_or_else(|| "(no output)".into());
                    concat(&[&units(prefix), text.slice(0, Some(1500)).units()])
                }
                Err(error) => {
                    failures += 1;
                    let reason = JsString::from(error_text(error));
                    concat(&[&units("FAILED: "), reason.slice(0, Some(300)).units()])
                }
            };
            lines.push(concat(&[head.units(), body.units()]));
        }
        if failures > 0 {
            lines.push(format!("\n{failures} of {count} subtasks failed — handle them before reporting completion.").into());
        }

        Ok(ToolExecutionResult {
            content: js_join(&lines, "\n"),
            is_error: Some(failures == count),
            metadata: None,
        })
    }
}

#[async_trait::async_trait(?Send)]
impl IToolBase for SwarmTool {
    fn name(&self) -> String {
        NAME.to_owned()
    }

    fn description(&self) -> String {
        DESCRIPTION.to_owned()
    }

    fn input_schema(&self) -> Object {
        let names: Vec<&str> = self.types.iter().map(|t| t.name.as_str()).collect();
        let mut kind = Object::new();
        kind.insert("type", "string");
        kind.insert(
            "enum",
            Value::Array(names.iter().map(|n| Value::from(*n)).collect()),
        );
        kind.insert(
            "description",
            format!(
                "Delegation type: one of {} (defaults to {})",
                names.join(", "),
                names
                    .first()
                    .copied()
                    .unwrap_or("the first configured type")
            ),
        );
        let mut item = Object::new();
        item.insert("task", string_property("What this sub-agent must do"));
        item.insert("type", Value::Object(kind));
        item.insert("context", string_property("Extra context for this subtask"));
        let mut tasks = Object::new();
        tasks.insert("type", "array");
        tasks.insert(
            "description",
            "Independent subtasks to run concurrently (2-12).",
        );
        tasks.insert("items", Value::Object(object_schema(item, "task")));
        let mut properties = Object::new();
        properties.insert("tasks", Value::Object(tasks));
        object_schema(properties, "tasks")
    }

    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        self.run(&input, context).await
    }
}

impl ITool for SwarmTool {
    fn execute_raw(
        &self,
        input: &Value,
        _context: &ToolContext,
    ) -> Option<LocalFuture<'_, Result<ToolExecutionResult, AppError>>> {
        matches!(input, Value::Null)
            .then(|| Box::pin(async { Err(null_input_error("tasks")) }) as LocalFuture<'_, _>)
    }

    fn metadata(&self) -> Option<ToolMetadata> {
        Some(delegation_metadata(
            NAME,
            "Run independent subtasks in parallel across available sub-agent capacity",
        ))
    }
}

/// Offered only where delegation itself is. The original's default width is 3.
pub fn create_swarm_tool(
    types: &[DelegationTypeConfig],
    manager: &Rc<dyn Delegator>,
    parent: &DelegationParent,
    current_depth: f64,
    max_depth: f64,
    max_concurrent: Option<f64>,
) -> Vec<Rc<SwarmTool>> {
    if current_depth >= max_depth || types.is_empty() {
        return Vec::new();
    }
    vec![Rc::new(SwarmTool::new(
        types.to_vec(),
        manager.clone(),
        parent.clone(),
        current_depth + 1.0,
        max_concurrent.unwrap_or(3.0),
    ))]
}
