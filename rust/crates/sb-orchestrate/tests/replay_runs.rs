//! Whole supervisor runs against what the original recorded: the order nodes start and end, the
//! provider each got, every event, every verification and the aggregated result.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::supervisor::supervisor_types::NodeWorkspaces;
use sb_contracts::config::subsystem_config_types::{
    ComplexityThreshold, SupervisorConfig, VerificationMode,
};
use sb_contracts::dashboard::workspace_events::WorkspaceEvent as Event;
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_contracts::supervisor::supervisor_types::{
    FileChange, FileChangeAction, NodeResult, NodeStatus, SupervisorContext, SupervisorResult,
};
use sb_contracts::traits::NodeSupervisor;
use sb_goals::goals::decompose::decomposer::DecomposeOptions;
use sb_goals::goals::goal_storage::NodeUpdate;
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, CapabilityTag, Preference, TaggedGoalNode, Verdict,
    VerificationVerdict,
};
use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};
use sb_orchestrate::supervisor::capability_matcher::CapabilityMatcher;
use sb_orchestrate::supervisor::provider_assigner::{ProviderAssigner, ProviderDescriptor};
use sb_orchestrate::supervisor::supervisor_brain::{
    ExecuteNodeFn, NodeStatusStore, SupervisorBrain, SupervisorBrainOptions, SupervisorDecomposer,
};
use sb_orchestrate::supervisor::supervisor_dispatcher::{
    DispatcherConfig, DispatcherOptions, SupervisorDispatcher,
};
use sb_replay::{Case, Outcome, assert_replay, to_number};
use sb_rt::{AbortController, AbortReason, AbortSignal, Emit, Task, date_now, set_timeout, start};

type Trace = Rc<RefCell<Vec<JsString>>>;

fn push(trace: &Trace, line: impl Into<JsString>) {
    trace.borrow_mut().push(line.into());
}

fn text(value: &Value, key: &str) -> Option<JsString> {
    value.get(key).and_then(Value::as_str).cloned()
}

fn plain(value: &Value, key: &str) -> Option<String> {
    text(value, key).map(|s| s.to_string_lossy())
}

fn num(value: &Value, key: &str) -> Option<f64> {
    value.get(key).map(to_number)
}

fn truthy(value: &Value, key: &str) -> bool {
    matches!(value.get(key), Some(Value::Bool(true)))
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// The canonical text of a value: keys sorted, `undefined` dropped.

fn canonical(value: &Value) -> String {
    match value {
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(canonical).collect();
            format!("[{}]", items.join(","))
        }
        Value::Object(object) => {
            let mut entries: Vec<(&JsString, &Value)> = object
                .iter()
                .filter(|(_, v)| !matches!(v, Value::Undefined))
                .collect();
            entries.sort_by(|a, b| a.0.units().cmp(b.0.units()));
            let entries: Vec<String> = entries
                .iter()
                .map(|(k, v)| {
                    let key = stringify(&Value::String((*k).clone())).unwrap();
                    format!("{key}:{}", canonical(v))
                })
                .collect();
            format!("{{{}}}", entries.join(","))
        }
        other => stringify(other).unwrap(),
    }
}

struct Obj(Object);

impl Obj {
    fn new() -> Self {
        Obj(Object::new())
    }

    fn put(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.0.insert(key, value.into());
        self
    }

    fn opt<T: Into<Value>>(self, key: &str, value: Option<T>) -> Self {
        match value {
            Some(value) => self.put(key, value),
            None => self,
        }
    }

    fn done(self) -> Value {
        Value::Object(self.0)
    }
}

fn s(value: &str) -> Value {
    Value::String(value.into())
}

fn n(value: f64) -> Value {
    Value::Number(value)
}

fn arr<T>(items: impl IntoIterator<Item = T>, f: impl FnMut(T) -> Value) -> Value {
    Value::Array(items.into_iter().map(f).collect())
}

fn event_value(event: &Event, t0: f64) -> (&'static str, Value) {
    let since = |at: Option<f64>| at.map(|at| n(at - t0));
    let conversation = |o: Obj, id: &Option<String>| o.opt("conversationId", id.as_deref().map(s));
    match event {
        Event::MonitorDagInit(e) => (
            "monitor:dag_init",
            conversation(
                Obj::new()
                    .put("rootId", s(&e.root_id))
                    .put(
                        "nodes",
                        arr(&e.nodes, |node| {
                            Obj::new()
                                .put("id", s(&node.id))
                                .put("task", node.task.clone())
                                .put("status", s(&node.status))
                                .put("reviewStatus", s(&node.review_status))
                                .put("depth", n(node.depth))
                                .put("dependsOn", arr(&node.depends_on, |d| s(d)))
                                .done()
                        }),
                    )
                    .put(
                        "edges",
                        arr(&e.edges, |edge| {
                            Obj::new()
                                .put("source", s(&edge.source))
                                .put("target", s(&edge.target))
                                .done()
                        }),
                    ),
                &e.conversation_id,
            )
            .done(),
        ),
        Event::MonitorTaskUpdate(e) => (
            "monitor:task_update",
            conversation(
                Obj::new()
                    .put("rootId", s(&e.root_id))
                    .put("nodeId", s(&e.node_id))
                    .put("status", s(&e.status))
                    .opt("error", e.error.clone())
                    .opt("output", e.output.clone())
                    .opt("agentId", e.agent_id.as_deref().map(s))
                    .opt("phase", e.phase.map(|p| s(p.as_str())))
                    .opt("elapsed", e.elapsed.map(n))
                    .opt("startedAt", since(e.started_at))
                    .opt("completedAt", since(e.completed_at)),
                &e.conversation_id,
            )
            .done(),
        ),
        Event::MonitorAgentActivity(e) => (
            "monitor:agent_activity",
            conversation(
                Obj::new()
                    .opt("taskId", e.task_id.as_deref().map(s))
                    .put("action", s(&e.action))
                    .put("detail", e.detail.clone())
                    .put("timestamp", n(e.timestamp - t0)),
                &e.conversation_id,
            )
            .done(),
        ),
        Event::ProgressNarrative(e) => (
            "progress:narrative",
            conversation(
                Obj::new()
                    .opt("nodeId", e.node_id.as_deref().map(s))
                    .put("narrative", e.narrative.clone())
                    .put("lang", s(&e.lang)),
                &e.conversation_id,
            )
            .done(),
        ),
        Event::CanvasAgentDraw(e) => (
            "canvas:agent_draw",
            conversation(
                Obj::new()
                    .put("action", s(e.action.as_str()))
                    .put(
                        "shapes",
                        arr(&e.shapes, |shape| {
                            Obj::new()
                                .opt("type", shape.r#type.as_deref().map(s))
                                .put("id", s(&shape.id))
                                .put("props", Value::Object(shape.props.clone()))
                                .opt(
                                    "position",
                                    shape.position.as_ref().map(|p| {
                                        Obj::new().put("x", n(p.x)).put("y", n(p.y)).done()
                                    }),
                                )
                                .opt(
                                    "connections",
                                    shape.connections.as_ref().map(|c| arr(c, |c| s(c))),
                                )
                                .done()
                        }),
                    )
                    .opt("layout", e.layout.map(|l| s(l.as_str())))
                    .opt("intent", e.intent.clone())
                    .opt("autoSwitch", e.auto_switch),
                &e.conversation_id,
            )
            .done(),
        ),
        Event::WorkspaceModeSuggest(e) => (
            "workspace:mode_suggest",
            conversation(
                Obj::new()
                    .put("mode", s(&e.mode))
                    .put("reason", e.reason.clone()),
                &e.conversation_id,
            )
            .done(),
        ),
        Event::SupervisorActivated(e) => (
            "supervisor:activated",
            Obj::new()
                .put("taskId", s(&e.task_id))
                .put("complexity", s(&e.complexity))
                .put("nodeCount", n(e.node_count))
                .done(),
        ),
        Event::SupervisorPlanReady(e) => {
            let mut assignments = Obj::new();
            for (id, a) in &e.assignments {
                assignments = assignments.put(
                    id,
                    Obj::new()
                        .put("provider", s(&a.provider))
                        .put("model", s(&a.model))
                        .done(),
                );
            }
            (
                "supervisor:plan_ready",
                Obj::new()
                    .put(
                        "dag",
                        Obj::new()
                            .put("rootId", s(&e.dag.root_id))
                            .put("nodeCount", n(e.dag.node_count))
                            .done(),
                    )
                    .put("assignments", assignments.done())
                    .done(),
            )
        }
        Event::SupervisorWaveStart(e) => (
            "supervisor:wave_start",
            Obj::new()
                .put("waveIndex", n(e.wave_index))
                .put(
                    "nodes",
                    arr(&e.nodes, |w| {
                        Obj::new()
                            .put("nodeId", s(&w.node_id))
                            .put("provider", s(&w.provider))
                            .done()
                    }),
                )
                .done(),
        ),
        Event::SupervisorNodeStart(e) => (
            "supervisor:node_start",
            Obj::new()
                .put("nodeId", s(&e.node_id))
                .put("provider", s(&e.provider))
                .put("model", s(&e.model))
                .put("wave", n(e.wave))
                .done(),
        ),
        Event::SupervisorNodeComplete(e) => (
            "supervisor:node_complete",
            Obj::new()
                .put("nodeId", s(&e.node_id))
                .put("status", s(&e.status))
                .put("duration", n(e.duration))
                .put("cost", n(e.cost))
                .done(),
        ),
        Event::SupervisorNodeFailed(e) => (
            "supervisor:node_failed",
            conversation(
                Obj::new()
                    .put("nodeId", s(&e.node_id))
                    .put("error", e.error.clone())
                    .put("failureLevel", n(e.failure_level))
                    .put("nextAction", s(&e.next_action)),
                &e.conversation_id,
            )
            .done(),
        ),
        Event::SupervisorWaveDone(e) => (
            "supervisor:wave_done",
            Obj::new()
                .put("waveIndex", n(e.wave_index))
                .put(
                    "results",
                    arr(&e.results, |r| {
                        Obj::new()
                            .put("nodeId", s(&r.node_id))
                            .put("status", s(&r.status))
                            .done()
                    }),
                )
                .put("totalCost", n(e.total_cost))
                .done(),
        ),
        Event::SupervisorVerifyStart(e) => (
            "supervisor:verify_start",
            Obj::new()
                .put("nodeId", s(&e.node_id))
                .put("verifierProvider", s(&e.verifier_provider))
                .done(),
        ),
        Event::SupervisorVerifyDone(e) => (
            "supervisor:verify_done",
            Obj::new()
                .put("nodeId", s(&e.node_id))
                .put("verdict", s(&e.verdict))
                .opt(
                    "issues",
                    e.issues
                        .as_ref()
                        .map(|i| arr(i, |i| Value::String(i.clone()))),
                )
                .done(),
        ),
        Event::SupervisorComplete(e) => (
            "supervisor:complete",
            Obj::new()
                .put("totalNodes", n(e.total_nodes))
                .put("succeeded", n(e.succeeded))
                .put("failed", n(e.failed))
                .put("blocked", n(e.blocked.unwrap()))
                .put("skipped", n(e.skipped))
                .put("cost", n(e.cost))
                .put("duration", n(e.duration))
                .done(),
        ),
        Event::SupervisorAborted(e) => (
            "supervisor:aborted",
            conversation(
                Obj::new()
                    .put("reason", e.reason.clone())
                    .put("completedNodes", n(e.completed_nodes))
                    .put("partialResult", e.partial_result),
                &e.conversation_id,
            )
            .done(),
        ),
        _ => panic!("an event the supervisor does not send"),
    }
}

struct Recorder {
    trace: Trace,
    t0: f64,
}

impl Emit<Event> for Recorder {
    fn emit(&self, event: &Event) {
        let (name, payload) = event_value(event, self.t0);
        let mut out = JsString::from(format!("emit {name} ").as_str());
        out.push(&JsString::from(canonical(&payload).as_str()));
        push(&self.trace, out);
    }
}

fn node_value(r: &NodeResult) -> Value {
    Obj::new()
        .put("nodeId", s(&r.node_id))
        .put("status", s(r.status.as_str()))
        .put("output", r.output.clone())
        .opt("blockedReason", r.blocked_reason.clone())
        .put("artifacts", n(r.artifacts.len() as f64))
        .put("provider", s(&r.provider))
        .put("model", s(&r.model))
        .put("cost", n(r.cost))
        .put("duration", n(r.duration))
        .opt("terminalKey", r.terminal_key.map(|k| s(k.as_str())))
        .opt("infrastructureFault", r.infrastructure_fault)
        .done()
}

fn result_value(r: &SupervisorResult) -> Value {
    Obj::new()
        .put("success", r.success)
        .put("partial", r.partial)
        .put("output", r.output.clone())
        .put("totalNodes", n(r.total_nodes))
        .put("succeeded", n(r.succeeded))
        .put("failed", n(r.failed))
        .put("blocked", n(r.blocked))
        .put("skipped", n(r.skipped))
        .put("totalCost", n(r.total_cost))
        .put("totalDuration", n(r.total_duration))
        .put("nodeResults", arr(&r.node_results, node_value))
        .opt(
            "verification",
            r.verification.map(|v| {
                Obj::new()
                    .put("candidates", n(v.candidates))
                    .put("verified", n(v.verified))
                    .put("approved", n(v.approved))
                    .put("flagged", n(v.flagged))
                    .put("rejected", n(v.rejected))
                    .put("notVerified", n(v.not_verified))
                    .opt("sameProvider", v.same_provider.map(n))
                    .done()
            }),
        )
        .done()
}

// ---------------------------------------------------------------------------------------------
// The scripted collaborators.

fn sleep(ms: f64) -> Task<()> {
    let done: Task<()> = Task::pending();
    let settle = done.clone();
    set_timeout(ms, move || settle.settle(()));
    done
}

fn never() -> Task<()> {
    Task::pending()
}

fn tree_of(scenario: &Value, t0: f64) -> GoalTree {
    let tree = scenario.get("tree").unwrap();
    let nodes: GoalNodes = list(tree, "nodes")
        .iter()
        .map(|node| {
            let id = plain(node, "id").unwrap();
            let parent_id = plain(node, "parentId");
            let goal = GoalNode {
                id: id.clone(),
                depth: if parent_id.is_none() { 0.0 } else { 1.0 },
                parent_id,
                task: text(node, "task").unwrap(),
                depends_on: list(node, "dependsOn")
                    .iter()
                    .map(|d| d.as_str().unwrap().to_string_lossy())
                    .collect(),
                status: GoalStatus::parse(&plain(node, "status").unwrap()).unwrap(),
                result: text(node, "result"),
                error: None,
                created_at: t0,
                updated_at: t0,
                started_at: None,
                completed_at: None,
                retry_count: None,
                redecomposition_count: None,
                review_status: None,
                review_iterations: None,
            };
            (id, goal)
        })
        .collect();
    GoalTree {
        root_id: plain(tree, "rootId").unwrap(),
        session_id: "session".into(),
        task_description: text(tree, "task").unwrap(),
        nodes,
        created_at: t0,
        plan_summary: text(tree, "planSummary"),
    }
}

async fn execute(
    scenario: Rc<Value>,
    trace: Trace,
    t0: f64,
    node: TaggedGoalNode,
    context: Option<SupervisorContext>,
    signal: AbortSignal,
) -> Result<NodeResult, AppError> {
    let empty = Value::Object(Object::new());
    let script = scenario
        .get("exec")
        .and_then(|e| e.get(&node.id))
        .unwrap_or(&empty)
        .clone();
    let seen = context
        .as_ref()
        .and_then(|c| c.goal_tree.as_ref())
        .map(|tree| {
            let mut out = JsString::from("");
            for (i, dep) in node.depends_on.iter().enumerate() {
                if i > 0 {
                    out.push(&JsString::from(";"));
                }
                out.push(&JsString::from(dep.as_str()));
                out.push(&JsString::from("="));
                let result = tree.nodes.get(dep).and_then(|n| n.result.clone());
                out.push(&result.unwrap_or_else(|| "-".into()));
            }
            out
        })
        .unwrap_or_default();
    let notice = node
        .time_budget_notice
        .as_ref()
        .filter(|n| !n.is_empty())
        .map_or_else(|| JsString::from("-"), |n| n.slice(0, Some(60)));
    let head = format!(
        "exec+ {} {} {} at={} deps=",
        node.id,
        node.assigned_provider.as_deref().unwrap_or("-"),
        node.assigned_model.as_deref().unwrap_or("-"),
        date_now() - t0
    );
    push(
        &trace,
        sb_js::js_concat(&[
            &JsString::from(head.as_str()),
            &seen,
            &JsString::from(" notice="),
            &notice,
        ]),
    );
    if truthy(&script, "forever") {
        never().await;
    }
    if truthy(&script, "hang") {
        let aborted: Task<()> = Task::pending();
        let settle = aborted.clone();
        signal.add_listener(move |_| {
            settle.settle(());
            Ok(())
        });
        aborted.await;
        sleep(num(&script, "after").unwrap_or(1.0)).await;
    } else {
        sleep(num(&script, "ms").unwrap_or(1.0)).await;
    }
    push(
        &trace,
        format!("exec- {} at={}", node.id, date_now() - t0).as_str(),
    );
    if let Some(message) = plain(&script, "throws") {
        return Err(AppError::new(message));
    }
    let status = plain(&script, "status").unwrap_or_else(|| "ok".into());
    Ok(NodeResult {
        node_id: node.id.clone(),
        status: NodeStatus::parse(&status).unwrap(),
        output: text(&script, "output")
            .unwrap_or_else(|| format!("done {}", node.id).as_str().into()),
        blocked_reason: text(&script, "blocked"),
        artifacts: (0..num(&script, "artifacts").unwrap_or(0.0) as usize)
            .map(|i| FileChange {
                path: format!("f{i}"),
                action: FileChangeAction::parse("modify").unwrap(),
            })
            .collect(),
        tool_results: Vec::new(),
        provider: plain(&script, "provider")
            .or(node.assigned_provider.clone())
            .unwrap_or_else(|| "unknown".into()),
        model: node
            .assigned_model
            .clone()
            .unwrap_or_else(|| "unknown".into()),
        cost: num(&script, "cost").unwrap_or(0.01),
        duration: num(&script, "ms").unwrap_or(1.0),
        terminal_key: None,
        infrastructure_fault: None,
    })
}

struct Decomposer {
    scenario: Rc<Value>,
    trace: Trace,
    t0: f64,
}

impl SupervisorDecomposer for Decomposer {
    fn should_decompose(&self, _: &JsString) -> bool {
        true
    }

    fn decompose_proactive(
        self: Rc<Self>,
        _: String,
        task: JsString,
        _: DecomposeOptions,
    ) -> Task<Result<GoalTree, AppError>> {
        start(async move {
            push(
                &self.trace,
                sb_js::js_concat(&[&JsString::from("decompose "), &task]),
            );
            sleep(3.0).await;
            Ok(tree_of(&self.scenario, self.t0))
        })
    }
}

struct Store(Trace);

impl NodeStatusStore for Store {
    fn update_node_status(
        &self,
        node_id: &str,
        status: &str,
        update: NodeUpdate,
    ) -> Result<(), AppError> {
        let shown = Obj::new()
            .opt("result", update.result)
            .opt("error", update.error)
            .opt("retry", update.retry_count.map(n))
            .done();
        let head = format!("store {node_id} {status} ");
        push(
            &self.0,
            sb_js::js_concat(&[
                &JsString::from(head.as_str()),
                &JsString::from(canonical(&shown).as_str()),
            ]),
        );
        Ok(())
    }
}

struct Lease;

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "lease".into()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        unreachable!()
    }
    fn source_root(&self) -> String {
        unreachable!()
    }
    fn lease_root(&self) -> String {
        unreachable!()
    }
    fn path(&self) -> String {
        unreachable!()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        0.0
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        unreachable!()
    }
    async fn release(&self) -> Result<(), AppError> {
        unreachable!()
    }
}

fn descriptors(scenario: &Value) -> Vec<ProviderDescriptor> {
    list(scenario, "providers")
        .iter()
        .map(|p| ProviderDescriptor {
            name: plain(p, "name").unwrap(),
            model: plain(p, "model").unwrap(),
            scores: match p.get("scores").unwrap() {
                Value::Object(scores) => scores
                    .iter()
                    .map(|(k, v)| {
                        let key = k.to_string_lossy();
                        let tag = [
                            CapabilityTag::Reasoning,
                            CapabilityTag::Vision,
                            CapabilityTag::CodeGen,
                            CapabilityTag::ToolUse,
                            CapabilityTag::LongContext,
                            CapabilityTag::Speed,
                            CapabilityTag::Cost,
                            CapabilityTag::Quality,
                            CapabilityTag::Creative,
                        ]
                        .into_iter()
                        .find(|tag| tag.as_str() == key)
                        .unwrap();
                        (tag, to_number(v))
                    })
                    .collect(),
                _ => panic!("scores"),
            },
        })
        .collect()
}

fn config(scenario: &Value) -> SupervisorConfig {
    let c = scenario.get("config").unwrap();
    SupervisorConfig {
        enabled: true,
        complexity_threshold: ComplexityThreshold::Moderate,
        max_parallel_nodes: num(c, "maxParallelNodes").unwrap(),
        node_timeout_ms: num(c, "nodeTimeoutMs").unwrap(),
        verification_mode: VerificationMode::parse(&plain(c, "verificationMode").unwrap()).unwrap(),
        verification_budget_pct: num(c, "verificationBudgetPct").unwrap(),
        triage_provider: "groq".into(),
        max_failure_budget: num(c, "maxFailureBudget").unwrap(),
        diversity_cap: num(c, "diversityCap").unwrap(),
    }
}

async fn run_dispatch(scenario: Rc<Value>, trace: Trace, t0: f64, controller: AbortController) {
    let config = config(&scenario);
    let providers = descriptors(&scenario);
    let root = plain(scenario.get("tree").unwrap(), "rootId").unwrap();
    let nodes: Vec<TaggedGoalNode> = tree_of(&scenario, t0)
        .nodes
        .iter()
        .filter(|(id, _)| **id != root)
        .enumerate()
        .map(|(i, (_, node))| {
            let provider = providers.get(i % providers.len().max(1));
            let mut node = node.clone();
            node.depth = 1.0;
            TaggedGoalNode {
                node,
                capability_profile: CapabilityProfile {
                    primary: vec![CapabilityTag::CodeGen],
                    preference: Preference::Quality,
                    confidence: 1.0,
                    source: CapabilitySource::Heuristic,
                },
                time_budget_notice: None,
                assigned_provider: provider.map(|p| p.name.clone()),
                assigned_model: provider.map(|p| p.model.clone()),
            }
        })
        .collect();
    let pace = num(&scenario, "turnPaceMs");
    let (script, log) = (scenario.clone(), trace.clone());
    let liveness = trace.clone();
    let dispatcher = Rc::new(SupervisorDispatcher::new(DispatcherOptions {
        execute_node: Rc::new(move |node, signal| {
            start(execute(script.clone(), log.clone(), t0, node, None, signal))
        }),
        config: DispatcherConfig {
            max_parallel_nodes: config.max_parallel_nodes,
            node_timeout_ms: config.node_timeout_ms,
            max_failure_budget: config.max_failure_budget,
            turn_pace_ms: Some(Rc::new(move || pace)),
            abandon_grace_ms: num(&scenario, "abandonGraceMs"),
        },
        event_emitter: Some(Rc::new(Recorder {
            trace: trace.clone(),
            t0,
        })),
        root_id: Some(root),
        conversation_id: plain(&scenario, "conversationId"),
        task_description: (!matches!(scenario.get("taskDescription"), Some(Value::Bool(false))))
            .then(|| text(&scenario, "task").unwrap()),
        display_task_labels: None,
        on_liveness: Some(Rc::new(move || push(&liveness, "liveness"))),
    }));
    let results = start(dispatcher.dispatch(nodes, Some(controller.signal().clone()))).await;
    let shown = canonical(&arr(&results, node_value));
    push(&trace, format!("results {shown}").as_str());
}

async fn run_brain(scenario: Rc<Value>, trace: Trace, t0: f64, controller: AbortController) {
    let verify = scenario.get("verify").filter(|v| !matches!(v, Value::Null));
    let verify_node = verify.map(|_| {
        let (scenario, trace) = (scenario.clone(), trace.clone());
        Rc::new(move |node: NodeResult, _: SupervisorContext| {
            let (scenario, trace) = (scenario.clone(), trace.clone());
            start(async move {
                let empty = Value::Object(Object::new());
                let script = scenario
                    .get("verify")
                    .and_then(|v| v.get(&node.node_id))
                    .unwrap_or(&empty)
                    .clone();
                push(
                    &trace,
                    format!("verify+ {} at={}", node.node_id, date_now() - t0).as_str(),
                );
                if truthy(&script, "hang") {
                    never().await;
                }
                sleep(num(&script, "ms").unwrap_or(1.0)).await;
                push(
                    &trace,
                    format!("verify- {} at={}", node.node_id, date_now() - t0).as_str(),
                );
                if let Some(message) = plain(&script, "throws") {
                    return Err(AppError::new(message));
                }
                Ok(VerificationVerdict {
                    verdict: match plain(&script, "verdict").as_deref() {
                        None | Some("approve") => Verdict::Approve,
                        Some("flag_issues") => Verdict::FlagIssues,
                        Some("reject") => Verdict::Reject,
                        _ => Verdict::Skipped,
                    },
                    issues: script
                        .get("issues")
                        .and_then(Value::as_array)
                        .map(|issues| issues.iter().map(|i| i.as_str().unwrap().clone()).collect()),
                    verifier_provider: "reviewer".into(),
                    independent: None,
                    unanswered: None,
                })
            })
        }) as sb_orchestrate::supervisor::supervisor_verification::NodeVerifier
    });
    let brain = SupervisorBrain::new(SupervisorBrainOptions {
        config: config(&scenario),
        decomposer: Rc::new(Decomposer {
            scenario: scenario.clone(),
            trace: trace.clone(),
            t0,
        }),
        capability_matcher: Rc::new(CapabilityMatcher::new(None)),
        provider_assigner: Rc::new(ProviderAssigner::new(
            descriptors(&scenario),
            Rc::new(|_| true),
            None,
        )),
        event_emitter: Some(Rc::new(Recorder {
            trace: trace.clone(),
            t0,
        })),
        verify_node,
        goal_storage: truthy(&scenario, "storage")
            .then(|| Rc::new(Store(trace.clone())) as Rc<dyn NodeStatusStore>),
    });
    let (script, log) = (scenario.clone(), trace.clone());
    let execute_node: ExecuteNodeFn = Rc::new(move |node, context, signal| {
        start(execute(
            script.clone(),
            log.clone(),
            t0,
            node,
            Some(context),
            signal,
        ))
    });
    brain.set_execute_node(execute_node);

    let mut context = SupervisorContext {
        envelope: Default::default(),
        signal: Some(controller.signal().clone()),
        planning_prompt: text(&scenario, "planningPrompt"),
        goal_tree: (!truthy(&scenario, "decompose")).then(|| tree_of(&scenario, t0)),
        on_goal_decomposed: None,
        on_planning_usage: None,
        report_update: None,
        on_liveness: None,
        run_budget: None,
        node_budget: None,
    };
    context.envelope.chat_id = "chat".into();
    context.envelope.conversation_id = plain(&scenario, "conversationId");
    let liveness = trace.clone();
    context.on_liveness = Some(Rc::new(move || push(&liveness, "liveness")));
    if truthy(&scenario, "publish") {
        let log = trace.clone();
        context.on_goal_decomposed = Some(Rc::new(move |tree: GoalTree| {
            let mut out = JsString::from(format!("publish {} ", tree.root_id).as_str());
            for (i, (id, node)) in tree.nodes.iter().enumerate() {
                if i > 0 {
                    out.push(&JsString::from("|"));
                }
                out.push(&JsString::from(format!("{id}:").as_str()));
                out.push(&node.task);
            }
            push(&log, out);
            Ok(())
        }));
    }
    if truthy(&scenario, "report") {
        let log = trace.clone();
        context.report_update = Some(Rc::new(move |markdown: JsString| {
            push(
                &log,
                sb_js::js_concat(&[&JsString::from("report "), &markdown]),
            );
            Some(Box::pin(async { Ok(()) }) as _)
        }));
    }
    if let Some(lease) = plain(&scenario, "lease") {
        context.envelope.workspace_lease = Some(Rc::new(Lease));
        if lease == "perNode" {
            context.envelope.node_workspaces = Some(NodeWorkspaces::PerNode);
        }
    }
    let task = plain(&scenario, "task").unwrap();
    let outcome = start(async move { brain.execute(task, context).await }).await;
    match outcome {
        Ok(None) => push(&trace, "result null"),
        Ok(Some(result)) => {
            let shown = canonical(&result_value(&result));
            push(&trace, format!("result {shown}").as_str());
        }
        Err(error) => push(&trace, format!("throw {}", error.message).as_str()),
    }
}

fn run_case(case: &Case) -> Outcome {
    let scenario = Rc::new(case.input.clone());
    let lines = sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let t0 = date_now();
        let trace: Trace = Rc::default();
        let controller = AbortController::default();
        if let Some(at) = num(&scenario, "abortAt") {
            let controller = controller.clone();
            set_timeout(at, move || controller.abort(AbortReason::Aborted));
        }
        if plain(&scenario, "kind").as_deref() == Some("dispatch") {
            run_dispatch(scenario, trace.clone(), t0, controller).await;
        } else {
            run_brain(scenario, trace.clone(), t0, controller).await;
        }
        push(&trace, format!("end at={}", date_now() - t0).as_str());
        trace.take()
    })
    .unwrap();
    Outcome::Ok(arr(lines, Value::String))
}

/// Shows where the first differing trace parts.
fn first_difference(cases: &[Case]) {
    for case in cases {
        let got = run_case(case);
        let (Outcome::Ok(got), Outcome::Ok(want)) = (&got, &case.expect) else {
            continue;
        };
        let (got, want) = (got.as_array().unwrap(), want.as_array().unwrap());
        let at = (0..got.len().max(want.len())).find(|&i| got.get(i) != want.get(i));
        if let Some(at) = at {
            let show = |lines: &[Value]| {
                lines
                    .get(at)
                    .and_then(Value::as_str)
                    .map(|l| l.to_string_lossy())
            };
            eprintln!(
                "{}: line {at}\n  got  {:?}\n  want {:?}",
                case.name,
                show(got),
                show(want)
            );
            return;
        }
    }
}

#[test]
fn whole_runs_are_as_recorded() {
    let dir = std::env::temp_dir().join(format!("sb-orchestrate-replay-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("run.log");
    sb_log::logger::create_logger("error", log.to_str().unwrap()).unwrap();
    let held_out = std::env::var_os("SB_HELD_OUT");
    let path = held_out.map_or_else(
        || {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/sb-orchestrate/W8-SUP1/run.json")
        },
        std::path::PathBuf::from,
    );
    let cases = sb_replay::load(&path).unwrap();
    assert!(cases.len() > 100, "the fixture holds the runs");
    first_difference(&cases);
    assert_replay(&path, run_case);
}
