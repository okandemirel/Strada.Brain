//! `supervisor/supervisor-dispatcher.ts`: waves of assigned nodes, run under a semaphore, a
//! failure budget and a time budget per node.
//!
//! The original's retry of a transient error is not here: the production `executeNode` catches
//! every throw, so what reaches this layer is the node's time budget or a throw no worker made.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::dashboard::workspace_events::{
    MonitorAgentActivity, MonitorPhase, MonitorTaskUpdate, ProgressNarrative,
    SupervisorNodeComplete, SupervisorNodeFailed, SupervisorNodeStart, SupervisorWaveDone,
    SupervisorWaveNode, SupervisorWaveResult, SupervisorWaveStart, WorkspaceEvent,
};
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus};
use sb_goals::supervisor::supervisor_feedback::{
    CanvasTaskStatus, SummaryTone, WaveParams, build_supervisor_canvas_node_update,
    build_supervisor_canvas_summary_update, build_supervisor_node_narrative,
    build_supervisor_wave_narrative,
};
use sb_goals::supervisor::supervisor_types::TaggedGoalNode;
use sb_js::JsString;
use sb_js::number::{js_max, js_min, round};
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_providers::agents::providers::provider_call_log::median_turn_ms;
use sb_rt::common::asking_a_person::{Deadline, start_deadline};
use sb_rt::{
    AbortController, AbortReason, AbortSignal, Emit, Task, all, date_now, race, set_timeout, start,
};
use sb_values::agents::autonomy::terminal_key::TerminalKey;

use crate::supervisor::text::{head, js, trimmed};

/// How much of a node's output the goal row keeps.
const NODE_OUTPUT_PERSIST_CHARS: usize = 2000;

pub const NODE_ABANDON_GRACE_MS: f64 = 90_000.0;
/// A node needs room for this many turns at the measured pace.
pub const MIN_TURNS_PER_NODE: f64 = 30.0;
/// No pace makes a node's budget longer than this.
pub const NODE_BUDGET_CAP_MS: f64 = 3.0 * 60.0 * 60_000.0;

const CANCELLED_REASON: &str = "Cancelled: control-plane abort";

/// The measured median turn latency; the provider-call gauge when absent.
pub type TurnPace = Rc<dyn Fn() -> Option<f64>>;

#[derive(Clone)]
pub struct DispatcherConfig {
    pub max_parallel_nodes: f64,
    /// The configured floor of a node's time budget.
    pub node_timeout_ms: f64,
    pub max_failure_budget: f64,
    pub turn_pace_ms: Option<TurnPace>,
    pub abandon_grace_ms: Option<f64>,
}

pub type ExecuteNode =
    Rc<dyn Fn(TaggedGoalNode, AbortSignal) -> Task<Result<NodeResult, AppError>>>;

pub struct DispatcherOptions {
    pub execute_node: ExecuteNode,
    pub config: DispatcherConfig,
    pub event_emitter: Option<Rc<dyn Emit<WorkspaceEvent>>>,
    pub root_id: Option<String>,
    /// Conversation scope for per-conversation root grouping in the monitor.
    pub conversation_id: Option<String>,
    pub task_description: Option<JsString>,
    pub display_task_labels: Option<Rc<HashMap<String, JsString>>>,
    /// Called on every node status change, purely as a liveness signal.
    pub on_liveness: Option<Rc<dyn Fn()>>,
}

/// A queue-based semaphore.
struct Semaphore {
    max: f64,
    running: Cell<f64>,
    queue: RefCell<VecDeque<Task<()>>>,
}

impl Semaphore {
    fn new(max: f64) -> Self {
        Self {
            max,
            running: Cell::new(0.0),
            queue: RefCell::default(),
        }
    }

    /// The promise `acquire()` returns.
    fn acquire(&self) -> Task<()> {
        if self.running.get() < self.max {
            self.running.set(self.running.get() + 1.0);
            return start(async {});
        }
        let turn: Task<()> = Task::pending();
        self.queue.borrow_mut().push_back(turn.clone());
        // `async acquire()` returns a new promise here: a microtask of its own subscribes to it,
        // and its reaction settles the promise the caller awaits.
        let acquired: Task<()> = Task::pending();
        let settle = acquired.clone();
        start(async move {
            start(async {}).await;
            turn.react(move |()| settle.settle(()));
        });
        acquired
    }

    fn release(&self) {
        self.running.set(self.running.get() - 1.0);
        let next = self.queue.borrow_mut().pop_front();
        if let Some(next) = next {
            self.running.set(self.running.get() + 1.0);
            next.settle(());
        }
    }
}

/// Failures counted against the configured budget.
struct FailureBudget {
    consumed: Cell<f64>,
    limit: f64,
}

impl FailureBudget {
    fn exhausted(&self) -> bool {
        self.consumed.get() >= self.limit
    }

    fn fail(&self) {
        self.consumed.set(self.consumed.get() + 1.0);
    }
}

/// What `executeWithTimeout` threw.
#[derive(Clone)]
struct NodeError {
    message: JsString,
    /// The original's `NodeTimeoutError`.
    timed_out: bool,
}

/// What one `dispatch` call shares with the node runs it starts.
struct Run {
    results: RefCell<Vec<NodeResult>>,
    failed: RefCell<HashSet<String>>,
    failure_count: Cell<f64>,
    budget_exhausted: Cell<bool>,
    concurrency: Semaphore,
    budget: FailureBudget,
}

pub struct SupervisorDispatcher {
    execute_node: ExecuteNode,
    config: DispatcherConfig,
    emitter: Option<Rc<dyn Emit<WorkspaceEvent>>>,
    on_liveness: Option<Rc<dyn Fn()>>,
    root_id: Option<String>,
    conversation_id: Option<String>,
    task_description: Option<JsString>,
    display_task_labels: Option<Rc<HashMap<String, JsString>>>,
    /// Nodes in a terminal state: stale events of runs still going are not sent.
    terminated: RefCell<HashSet<String>>,
    budget_raise_logged: Cell<bool>,
    /// Node runs that outlived their budget or abort and are still in flight.
    abandoned: RefCell<Vec<Task<()>>>,
}

/// `setTimeout(resolve, ms)` as a promise, settling with `value`.
fn delay<T: Clone + 'static>(ms: f64, value: T) -> Task<T> {
    let done: Task<T> = Task::pending();
    let settle = done.clone();
    set_timeout(ms, move || settle.settle(value));
    done
}

/// `String(node.assignedProvider ?? fallback)`.
fn provider_or<'a>(node: &'a TaggedGoalNode, fallback: &'a str) -> &'a str {
    node.assigned_provider.as_deref().unwrap_or(fallback)
}

impl SupervisorDispatcher {
    pub fn new(options: DispatcherOptions) -> Self {
        Self {
            execute_node: options.execute_node,
            config: options.config,
            emitter: options.event_emitter,
            on_liveness: options.on_liveness,
            root_id: options.root_id,
            conversation_id: options.conversation_id,
            task_description: options.task_description,
            display_task_labels: options.display_task_labels,
            terminated: RefCell::default(),
            budget_raise_logged: Cell::new(false),
            abandoned: RefCell::default(),
        }
    }

    fn emit(&self, event: WorkspaceEvent) {
        if let Some(emitter) = &self.emitter {
            emitter.emit(&event);
        }
    }

    fn display_node(&self, node: &TaggedGoalNode) -> TaggedGoalNode {
        let mut shown = node.clone();
        let label = self
            .display_task_labels
            .as_ref()
            .and_then(|labels| labels.get(node.id.as_str()));
        if let Some(label) = label
            && !label.is_empty()
            && *label != node.task
        {
            shown.node.task = label.clone();
        }
        shown
    }

    /// The scope every narrating frame carries.
    fn scope(&self) -> Option<String> {
        self.conversation_id.clone().filter(|id| !id.is_empty())
    }

    fn emit_activity(&self, detail: JsString, task_id: Option<&str>, action: &str) {
        if self.emitter.is_none() {
            return;
        }
        self.emit(WorkspaceEvent::MonitorAgentActivity(MonitorAgentActivity {
            task_id: task_id.filter(|id| !id.is_empty()).map(str::to_string),
            action: action.to_string(),
            tool: None,
            detail,
            timestamp: date_now(),
            conversation_id: self.scope(),
        }));
    }

    fn emit_node_workspace_status(
        &self,
        node: &TaggedGoalNode,
        status: &str,
        result: Option<&NodeResult>,
        error: Option<&JsString>,
    ) {
        // Before the root id guard: liveness is about the task being alive.
        if let Some(on_liveness) = &self.on_liveness {
            on_liveness();
        }
        let Some(root_id) = self.root_id.as_deref().filter(|id| !id.is_empty()) else {
            return;
        };
        let node_id = node.id.clone();
        if self.terminated.borrow().contains(&node_id) && status == "executing" {
            return;
        }
        if matches!(status, "failed" | "completed" | "skipped") {
            self.terminated.borrow_mut().insert(node_id.clone());
        }
        if self.emitter.is_none() {
            return;
        }
        let executing = status == "executing";
        let started_at = executing.then(date_now);
        let completed_at = (!executing).then(date_now);
        self.emit(WorkspaceEvent::MonitorTaskUpdate(MonitorTaskUpdate {
            root_id: root_id.to_string(),
            node_id,
            status: status.to_string(),
            agent_id: Some(provider_or(node, "unknown").to_string()),
            phase: Some(if executing {
                MonitorPhase::Acting
            } else {
                MonitorPhase::Observing
            }),
            started_at,
            completed_at,
            elapsed: result
                .map(|r| r.duration)
                .filter(|d| *d != 0.0 && !d.is_nan()),
            output: result
                .filter(|r| !trimmed(&r.output).is_empty())
                .map(|r| head(&r.output, NODE_OUTPUT_PERSIST_CHARS)),
            error: error.filter(|e| !e.is_empty()).cloned(),
            conversation_id: self.scope(),
            review_status: None,
            progress: None,
        }));
    }

    fn emit_node_narrative(
        &self,
        node: &TaggedGoalNode,
        status: CanvasTaskStatus,
        reason: Option<&JsString>,
    ) {
        if self.terminated.borrow().contains(node.id.as_str())
            && matches!(
                status,
                CanvasTaskStatus::Running | CanvasTaskStatus::Verifying
            )
        {
            return;
        }
        let Some(task) = self.task_description.as_ref().filter(|t| !t.is_empty()) else {
            return;
        };
        let feedback = build_supervisor_node_narrative(
            task,
            &self.display_node(node),
            status,
            reason.filter(|r| !r.is_empty()),
        );
        self.emit(WorkspaceEvent::ProgressNarrative(ProgressNarrative {
            node_id: Some(node.id.clone()),
            narrative: feedback.narrative,
            lang: feedback.language.as_str().to_string(),
            conversation_id: self.scope(),
            milestone: None,
        }));
    }

    fn emit_node_canvas_update(&self, node: &TaggedGoalNode, status: CanvasTaskStatus) {
        if self.terminated.borrow().contains(node.id.as_str())
            && matches!(
                status,
                CanvasTaskStatus::Running | CanvasTaskStatus::Verifying
            )
        {
            return;
        }
        if self.emitter.is_none() {
            return;
        }
        let mut draw = build_supervisor_canvas_node_update(&self.display_node(node), status);
        if let Some(scope) = self.scope() {
            draw.conversation_id = Some(scope);
        }
        self.emit(WorkspaceEvent::CanvasAgentDraw(draw));
    }

    fn emit_node_complete(&self, node: &TaggedGoalNode, result: &NodeResult) {
        self.emit(WorkspaceEvent::SupervisorNodeComplete(
            SupervisorNodeComplete {
                node_id: node.id.clone(),
                status: result.status.as_str().to_string(),
                duration: result.duration,
                cost: result.cost,
            },
        ));
    }

    /// `emitSkippedNode` and `emitCancelledNode`. A cancel is not an error: it goes through the
    /// skipped path of the UI.
    fn emit_unrun_node(
        &self,
        node: &TaggedGoalNode,
        status: NodeStatus,
        reason: &str,
    ) -> NodeResult {
        let result = make_result(node, status, JsString::from(reason));
        self.emit_node_workspace_status(node, "skipped", Some(&result), None);
        self.emit_node_narrative(
            node,
            CanvasTaskStatus::Skipped,
            Some(&JsString::from(reason)),
        );
        self.emit_node_canvas_update(node, CanvasTaskStatus::Skipped);
        let action = if status == NodeStatus::Cancelled {
            "supervisor_node_cancelled"
        } else {
            "supervisor_node_skipped"
        };
        self.emit_activity(JsString::from(reason), Some(&node.id), action);
        self.emit_node_complete(node, &result);
        result
    }

    fn skipped(&self, node: &TaggedGoalNode, reason: &str) -> NodeResult {
        self.emit_unrun_node(node, NodeStatus::Skipped, reason)
    }

    fn cancelled(&self, node: &TaggedGoalNode) -> NodeResult {
        self.emit_unrun_node(node, NodeStatus::Cancelled, CANCELLED_REASON)
    }

    /// Topological sort of nodes into dependency waves. Nodes in a cycle are left out.
    pub fn compute_waves(&self, nodes: &[TaggedGoalNode]) -> Vec<Vec<TaggedGoalNode>> {
        let ids: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
        let mut assigned: HashSet<&str> = HashSet::new();
        let mut waves = Vec::new();
        while assigned.len() < nodes.len() {
            let wave: Vec<&TaggedGoalNode> = nodes
                .iter()
                .filter(|node| !assigned.contains(node.id.as_str()))
                .filter(|node| {
                    node.depends_on
                        .iter()
                        .all(|dep| !ids.contains(dep.as_str()) || assigned.contains(dep.as_str()))
                })
                .collect();
            if wave.is_empty() {
                break;
            }
            for node in &wave {
                assigned.insert(node.id.as_str());
            }
            waves.push(wave.into_iter().cloned().collect());
        }
        waves
    }

    /// The nodes `compute_waves` could not schedule.
    pub fn find_unschedulable_nodes(
        &self,
        nodes: &[TaggedGoalNode],
        waves: &[Vec<TaggedGoalNode>],
    ) -> Vec<TaggedGoalNode> {
        let scheduled: HashSet<&str> = waves.iter().flatten().map(|n| n.id.as_str()).collect();
        nodes
            .iter()
            .filter(|n| !scheduled.contains(n.id.as_str()))
            .cloned()
            .collect()
    }

    /// Runs the nodes in wave order, at most `max_parallel_nodes` of a wave at once.
    ///
    /// `await dispatcher.dispatch(..)` is `start(dispatcher.dispatch(..)).await`.
    pub async fn dispatch(
        self: Rc<Self>,
        nodes: Vec<TaggedGoalNode>,
        signal: Option<AbortSignal>,
    ) -> Vec<NodeResult> {
        let aborted = || signal.as_ref().is_some_and(AbortSignal::aborted);
        let waves = self.compute_waves(&nodes);
        let run = Rc::new(Run {
            results: RefCell::default(),
            failed: RefCell::default(),
            failure_count: Cell::new(0.0),
            budget_exhausted: Cell::new(false),
            concurrency: Semaphore::new(self.config.max_parallel_nodes),
            budget: FailureBudget {
                consumed: Cell::new(0.0),
                limit: self.config.max_failure_budget,
            },
        });

        // Nodes stuck in a dependency cycle are failed up front.
        let unschedulable = self.find_unschedulable_nodes(&nodes, &waves);
        for node in &unschedulable {
            let reason = JsString::from(
                "dependency cycle: this node's dependencies can never all resolve, so it was never scheduled",
            );
            let mut result = make_result(node, NodeStatus::Failed, reason.clone());
            result.provider = provider_or(node, "unassigned").to_string();
            result.model = String::new();
            run.results.borrow_mut().push(result);
            self.emit_node_narrative(node, CanvasTaskStatus::Failed, Some(&reason));
        }
        if !unschedulable.is_empty() {
            let ids: Vec<sb_js::json::Value> = unschedulable
                .iter()
                .map(|n| sb_js::json::Value::from(n.id.as_str()))
                .collect();
            let mut meta = Meta::new();
            meta.insert(
                "unschedulableNodeIds",
                MetaValue::Data(sb_js::json::Value::Array(ids)),
            );
            meta.insert("scheduled", (nodes.len() - unschedulable.len()) as f64);
            meta.insert("total", nodes.len() as f64);
            let _ =
                get_logger_safe().warn("Supervisor: goal contains a dependency cycle", Some(meta));
        }
        // A skipped node leaves its dependents unsatisfied just like a failed one.
        let mut skipped: HashSet<String> = HashSet::new();
        let total_waves = waves.len();

        for (wave_index, wave) in waves.iter().enumerate() {
            if aborted() {
                break;
            }
            if run.budget_exhausted.get() {
                // Every node of a later wave is accounted for, and nothing is launched.
                for node in wave {
                    skipped.insert(node.id.clone());
                    let dependency_failed = {
                        let failed = run.failed.borrow();
                        node.depends_on.iter().any(|dep| failed.contains(dep))
                    };
                    let result = self.skipped(
                        node,
                        if dependency_failed {
                            "Skipped: dependency failed"
                        } else {
                            "Skipped: budget exhausted"
                        },
                    );
                    run.results.borrow_mut().push(result);
                }
                continue;
            }

            self.emit(WorkspaceEvent::SupervisorWaveStart(SupervisorWaveStart {
                wave_index: wave_index as f64,
                nodes: wave
                    .iter()
                    .map(|n| SupervisorWaveNode {
                        node_id: n.id.clone(),
                        provider: provider_or(n, "unknown").to_string(),
                    })
                    .collect(),
            }));
            if aborted() {
                break;
            }
            self.narrate_wave(wave, wave_index, total_waves);

            let mut in_flight: Vec<Task<()>> = Vec::new();
            let wave_results: Rc<RefCell<Vec<NodeResult>>> = Rc::default();

            for node in wave {
                let unsatisfied = {
                    let failed = run.failed.borrow();
                    node.depends_on
                        .iter()
                        .any(|dep| failed.contains(dep) || skipped.contains(dep))
                };
                if unsatisfied {
                    skipped.insert(node.id.clone());
                    let result = self.skipped(node, "Skipped: dependency failed");
                    run.results.borrow_mut().push(result);
                    continue;
                }

                if run.budget_exhausted.get() || aborted() {
                    // A cancel is excluded from the failure gate; a skip propagates.
                    let result = if aborted() {
                        self.cancelled(node)
                    } else {
                        skipped.insert(node.id.clone());
                        self.skipped(node, "Skipped: budget exhausted")
                    };
                    run.results.borrow_mut().push(result);
                    continue;
                }

                if run.budget.exhausted() {
                    run.budget_exhausted.set(true);
                    skipped.insert(node.id.clone());
                    let result = self.skipped(node, "Skipped: budget exhausted");
                    run.results.borrow_mut().push(result);
                    continue;
                }

                run.concurrency.acquire().await;

                if run.budget_exhausted.get() || aborted() || run.budget.exhausted() {
                    run.concurrency.release();
                    let result = if aborted() {
                        self.cancelled(node)
                    } else {
                        skipped.insert(node.id.clone());
                        self.skipped(node, "Skipped: budget exhausted")
                    };
                    run.results.borrow_mut().push(result);
                    continue;
                }

                in_flight.push(start(self.clone().run_node(
                    run.clone(),
                    wave_results.clone(),
                    node.clone(),
                    signal.clone(),
                    wave_index,
                )));
            }

            all(in_flight).await;
            let abandoned = self.abandoned.borrow().clone();
            if !abandoned.is_empty() {
                let grace = self
                    .config
                    .abandon_grace_ms
                    .unwrap_or(NODE_ABANDON_GRACE_MS);
                let mut meta = Meta::new();
                meta.insert("abandoned", abandoned.len() as f64);
                meta.insert("graceMs", grace);
                let _ = get_logger_safe().info(
                    "Waiting for abandoned node runs to settle before returning the results",
                    Some(meta),
                );
                race(vec![all(abandoned), delay(grace, Vec::new())]).await;
                self.abandoned.borrow_mut().clear();
            }

            let wave_results = wave_results.borrow();
            self.emit(WorkspaceEvent::SupervisorWaveDone(SupervisorWaveDone {
                wave_index: wave_index as f64,
                results: wave_results
                    .iter()
                    .map(|r| SupervisorWaveResult {
                        node_id: r.node_id.clone(),
                        status: r.status.as_str().to_string(),
                    })
                    .collect(),
                total_cost: wave_results.iter().fold(0.0, |sum, r| sum + r.cost),
            }));
        }

        run.results.take()
    }

    fn narrate_wave(&self, wave: &[TaggedGoalNode], wave_index: usize, total_waves: usize) {
        let Some(root_id) = self.root_id.as_deref().filter(|id| !id.is_empty()) else {
            return;
        };
        let Some(task) = self.task_description.as_ref().filter(|t| !t.is_empty()) else {
            return;
        };
        let nodes: Vec<TaggedGoalNode> = wave.iter().map(|n| self.display_node(n)).collect();
        let feedback = build_supervisor_wave_narrative(WaveParams {
            task,
            wave_index: wave_index as f64,
            total_waves: total_waves as f64,
            nodes: &nodes,
        });
        self.emit(WorkspaceEvent::ProgressNarrative(ProgressNarrative {
            node_id: None,
            narrative: feedback.narrative.clone(),
            lang: feedback.language.as_str().to_string(),
            conversation_id: self.scope(),
            milestone: None,
        }));
        if self.emitter.is_some() {
            let mut draw = build_supervisor_canvas_summary_update(
                root_id,
                &feedback.canvas_summary,
                SummaryTone::Active,
            );
            if let Some(scope) = self.scope() {
                draw.conversation_id = Some(scope);
            }
            self.emit(WorkspaceEvent::CanvasAgentDraw(draw));
        }
        self.emit_activity(feedback.narrative, None, "supervisor_wave_start");
    }

    /// The body of one in-flight task of a wave.
    async fn run_node(
        self: Rc<Self>,
        run: Rc<Run>,
        wave_results: Rc<RefCell<Vec<NodeResult>>>,
        node: TaggedGoalNode,
        signal: Option<AbortSignal>,
        wave_index: usize,
    ) {
        let result = start(
            self.clone()
                .execute_with_retry(node.clone(), signal, wave_index),
        )
        .await;
        run.results.borrow_mut().push(result.clone());

        if result.status == NodeStatus::Failed {
            run.failed.borrow_mut().insert(node.id.clone());
            run.failure_count.set(run.failure_count.get() + 1.0);
            run.budget.fail();
            if run.failure_count.get() >= self.config.max_failure_budget {
                run.budget_exhausted.set(true);
            }
            let shown = if result.output.is_empty() {
                JsString::from("Unknown error")
            } else {
                result.output.clone()
            };
            self.emit_node_workspace_status(&node, "failed", Some(&result), Some(&shown));
            self.emit_node_narrative(&node, CanvasTaskStatus::Failed, Some(&result.output));
            self.emit_node_canvas_update(&node, CanvasTaskStatus::Failed);
            self.emit_activity(
                result.output.clone(),
                Some(&node.id),
                "supervisor_node_failed",
            );
            self.emit(WorkspaceEvent::SupervisorNodeFailed(SupervisorNodeFailed {
                node_id: node.id.clone(),
                error: result.output.clone(),
                failure_level: 1.0,
                next_action: "skip".to_string(),
                conversation_id: self.scope(),
            }));
        } else {
            let ok = result.status == NodeStatus::Ok;
            let narrative_status = if ok {
                CanvasTaskStatus::Done
            } else {
                CanvasTaskStatus::Skipped
            };
            self.emit_node_workspace_status(
                &node,
                if ok { "completed" } else { "skipped" },
                Some(&result),
                (result.status == NodeStatus::Skipped).then_some(&result.output),
            );
            self.emit_node_narrative(&node, narrative_status, None);
            self.emit_node_canvas_update(&node, narrative_status);
            self.emit_activity(
                JsString::from(if ok { "Node completed" } else { "Node skipped" }),
                Some(&node.id),
                "supervisor_node_complete",
            );
            self.emit_node_complete(&node, &result);
        }
        wave_results.borrow_mut().push(result);
        run.concurrency.release();
    }

    /// One attempt; a throw becomes a failed or cancelled result.
    async fn execute_with_retry(
        self: Rc<Self>,
        node: TaggedGoalNode,
        signal: Option<AbortSignal>,
        wave_index: usize,
    ) -> NodeResult {
        self.emit(WorkspaceEvent::SupervisorNodeStart(SupervisorNodeStart {
            node_id: node.id.clone(),
            provider: provider_or(&node, "unknown").to_string(),
            model: node
                .assigned_model
                .as_deref()
                .unwrap_or("unknown")
                .to_string(),
            wave: wave_index as f64,
        }));
        self.emit_node_workspace_status(&node, "executing", None, None);
        self.emit_node_narrative(&node, CanvasTaskStatus::Running, None);
        self.emit_node_canvas_update(&node, CanvasTaskStatus::Running);
        self.emit_activity(
            js!("Started on ", provider_or(&node, "unknown")),
            Some(&node.id),
            "supervisor_node_start",
        );

        match start(
            self.clone()
                .execute_with_timeout(node.clone(), signal.clone()),
        )
        .await
        {
            Ok(result) => result,
            Err(error) => {
                if signal.as_ref().is_some_and(AbortSignal::aborted) {
                    return make_result(
                        &node,
                        NodeStatus::Cancelled,
                        JsString::from(CANCELLED_REASON),
                    );
                }
                let mut result = make_result(&node, NodeStatus::Failed, error.message);
                if error.timed_out {
                    result.terminal_key = Some(TerminalKey::CutShort);
                } else {
                    result.terminal_key = Some(TerminalKey::Error);
                    result.infrastructure_fault = Some(true);
                }
                result
            }
        }
    }

    /// The node's time budget, stated in the task it receives.
    fn with_deadline_notice(&self, node: &TaggedGoalNode, timeout_ms: f64) -> TaggedGoalNode {
        let mut noticed = node.clone();
        if node
            .time_budget_notice
            .as_ref()
            .is_some_and(|n| !n.is_empty())
        {
            return noticed;
        }
        let minutes = js_max(1.0, round(timeout_ms / 60_000.0));
        noticed.time_budget_notice = Some(js!(
            "TIME BUDGET: this node is cancelled after ",
            minutes,
            " minutes, and everything it has not committed is lost together with every node that depends on it. Long verification loops (a headless compile is minutes) burn it fast: finish and commit the smallest complete increment first, then continue; if the budget is nearly spent, commit what works and report precisely what remains."
        ));
        noticed
    }

    /// The configured floor, raised to `MIN_TURNS_PER_NODE` turns at the measured pace.
    fn node_budget_ms(&self) -> f64 {
        let base = self.config.node_timeout_ms;
        let pace = match &self.config.turn_pace_ms {
            Some(pace) => pace(),
            None => median_turn_ms(),
        };
        let Some(pace) = pace.filter(|p| p.is_finite() && *p > 0.0) else {
            return base;
        };
        let scaled = js_min(NODE_BUDGET_CAP_MS, round(MIN_TURNS_PER_NODE * pace));
        if scaled > base && !self.budget_raise_logged.get() {
            self.budget_raise_logged.set(true);
            let mut meta = Meta::new();
            meta.insert("configuredMs", base);
            meta.insert("budgetMs", scaled);
            meta.insert("medianTurnMs", round(pace));
            meta.insert("turns", MIN_TURNS_PER_NODE);
            let _ = get_logger_safe().info(
                "Node time budget raised to the measured turn pace",
                Some(meta),
            );
        }
        js_max(base, scaled)
    }

    async fn execute_with_timeout(
        self: Rc<Self>,
        node: TaggedGoalNode,
        external: Option<AbortSignal>,
    ) -> Result<NodeResult, NodeError> {
        let controller = AbortController::default();
        let started_at = date_now();
        let timeout_ms = self.node_budget_ms();
        let label = head(&node.task, 80);
        let plain = |message: JsString| NodeError {
            message,
            timed_out: false,
        };

        let mut listener = None;
        if let Some(signal) = &external {
            if signal.aborted() {
                return Err(plain(js!(
                    "Aborted before execution (node=\"",
                    &label,
                    "\", externally signalled)"
                )));
            }
            let controller = controller.clone();
            listener = Some(signal.add_listener(move |_| {
                controller.abort(AbortReason::Aborted);
                Ok(())
            }));
        }

        // The deadline aborts the node controller before it rejects, so on a timeout the abort
        // leg has rejected first.
        let timed_out = Rc::new(Cell::new(false));
        let timeout: Task<Outcome> = Task::pending();
        let deadline: Deadline = {
            let (controller, timed_out, timeout, label) = (
                controller.clone(),
                timed_out.clone(),
                timeout.clone(),
                label.clone(),
            );
            start_deadline(timeout_ms, move || {
                timed_out.set(true);
                controller.abort(AbortReason::Aborted);
                let elapsed = date_now() - started_at;
                timeout.settle(Err(thrown_error(&js!(
                    "Node time budget exhausted after ",
                    timeout_ms,
                    "ms (node=\"",
                    &label,
                    "\", elapsed=",
                    elapsed,
                    "ms, reason=per-node-timeout)"
                ))));
            })
        };

        let abort: Task<Outcome> = Task::pending();
        {
            let (leg, message) = (
                abort.clone(),
                thrown_error(&js!("Aborted (node=\"", &label, "\")")),
            );
            if controller.signal().aborted() {
                leg.settle(Err(message));
            } else {
                controller.signal().add_listener(move |_| {
                    leg.settle(Err(message));
                    Ok(())
                });
            }
        }

        let noticed = self.with_deadline_notice(&node, timeout_ms);
        // A question the node puts to a person spends none of this budget.
        let node_run = deadline.run(|| (self.execute_node)(noticed, controller.signal().clone()));
        // The node's own promise is a leg of the race: one derived from it would settle a
        // microtask later, and another node could launch in between.
        let outcome = race(vec![node_run.clone(), timeout, abort]).await.value;
        let result = match outcome {
            Ok(result) => Ok(result),
            Err(thrown) => {
                // The run is still in flight; `dispatch` waits for it, bounded.
                let gone: Task<()> = Task::pending();
                let settle = gone.clone();
                node_run.react(move |_| settle.settle(()));
                self.abandoned.borrow_mut().push(gone);

                let elapsed = date_now() - started_at;
                // Classify first, then abort.
                let aborted_before = controller.signal().aborted();
                let timed_out = timed_out.get();
                let reason = if timed_out {
                    "per-node-timeout"
                } else if external.as_ref().is_some_and(AbortSignal::aborted) {
                    "external-abort"
                } else if aborted_before {
                    "node-abort"
                } else {
                    "node-error"
                };
                let base = if timed_out {
                    js!("Node time budget exhausted after ", timeout_ms, "ms")
                } else {
                    JsString::from(thrown.message.as_str())
                };
                controller.abort(AbortReason::Aborted);
                let message = js!(
                    &base,
                    " [node=\"",
                    &label,
                    "\", elapsed=",
                    elapsed,
                    "ms, reason=",
                    reason,
                    "]"
                );
                let kept = if timed_out {
                    self.kept_work(&node_run, &base, timeout_ms, started_at)
                        .await
                } else {
                    None
                };
                kept.ok_or(NodeError { message, timed_out })
            }
        };

        deadline.clear();
        if let (Some(signal), Some(listener)) = (&external, listener) {
            signal.remove_listener(listener);
        }
        result
    }

    /// What a timed out run still hands back within the grace: work kept is not a failure.
    ///
    /// Its one await is the race, so it is awaited in place.
    async fn kept_work(
        &self,
        node_run: &Task<Result<NodeResult, AppError>>,
        base: &JsString,
        timeout_ms: f64,
        started_at: f64,
    ) -> Option<NodeResult> {
        let grace = self
            .config
            .abandon_grace_ms
            .unwrap_or(NODE_ABANDON_GRACE_MS);
        let settled: Task<Option<NodeResult>> = Task::pending();
        let settle = settled.clone();
        node_run.react(move |outcome| settle.settle(outcome.as_ref().ok().cloned()));
        let expired: Task<Option<NodeResult>> = Task::pending();
        let expire = expired.clone();
        delay(grace, ()).react(move |()| expire.settle(None));

        let mut settled = race(vec![settled, expired]).await.value?;
        if settled.artifacts.is_empty() {
            return None;
        }
        let kept = settled.status == NodeStatus::Ok;
        let changes = settled.artifacts.len();
        let report = head(&settled.output, 600);
        settled.output = if kept {
            js!(
                "TIME BUDGET EXHAUSTED after ",
                timeout_ms,
                "ms — the node's work is kept (",
                changes,
                " file change(s)); dependents run against it. Last report: ",
                &report
            )
        } else {
            js!(
                base,
                ", and the aborted run settled ",
                settled.status.as_str(),
                ": its ",
                changes,
                " file change(s) are not finished work. Last report: ",
                &report
            )
        };
        settled.status = if kept {
            NodeStatus::Ok
        } else {
            NodeStatus::Failed
        };
        settled.duration = date_now() - started_at;
        // Kept is not finished: the budget cut it off.
        settled.terminal_key = Some(TerminalKey::CutShort);
        Some(settled)
    }
}

/// What a leg of the node's race settles with. The message of the timeout and abort legs never
/// reaches a result, so an `AppError` holds it.
type Outcome = Result<NodeResult, AppError>;

fn thrown_error(message: &JsString) -> AppError {
    AppError::new(message.to_string_lossy())
}

fn make_result(node: &TaggedGoalNode, status: NodeStatus, output: JsString) -> NodeResult {
    NodeResult {
        node_id: node.id.clone(),
        status,
        output,
        blocked_reason: None,
        artifacts: Vec::new(),
        tool_results: Vec::new(),
        provider: provider_or(node, "unknown").to_string(),
        model: node
            .assigned_model
            .as_deref()
            .unwrap_or("unknown")
            .to_string(),
        cost: 0.0,
        duration: 0.0,
        terminal_key: None,
        infrastructure_fault: None,
    }
}
