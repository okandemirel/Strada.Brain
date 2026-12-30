//! Shared by the `ported_*` tests of the supervisor. Test data is invented.
#![allow(dead_code, clippy::unwrap_used)]

pub mod admission;
pub mod verifier;

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;
use std::sync::OnceLock;

use sb_contracts::AppError;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_contracts::supervisor::supervisor_types::{
    FileChange, FileChangeAction, NodeResult, NodeStatus,
};
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, CapabilityTag, Preference, TaggedGoalNode,
};
use sb_js::JsString;
use sb_log::logger::create_logger;
use sb_orchestrate::supervisor::supervisor_dispatcher::{
    DispatcherConfig, DispatcherOptions, ExecuteNode, SupervisorDispatcher,
};
use sb_rt::{AbortSignal, Emit, Task, start};

pub fn init_logger() {
    static DIR: OnceLock<std::path::PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("sb-orchestrate-sup1-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        create_logger("info", &dir.join("test.log").to_string_lossy()).unwrap();
        dir
    });
}

/// Runs a test under virtual time.
pub fn run(test: impl Future<Output = ()> + 'static) {
    init_logger();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        test.await;
    })
    .unwrap();
}

pub fn js(text: &str) -> JsString {
    JsString::from(text)
}

pub fn goal_node(id: &str, parent: Option<&str>, task: &str, deps: &[&str]) -> GoalNode {
    GoalNode {
        id: id.to_string(),
        parent_id: parent.map(str::to_string),
        task: js(task),
        depends_on: deps.iter().map(|d| (*d).to_string()).collect(),
        depth: if parent.is_some() { 1.0 } else { 0.0 },
        status: GoalStatus::Pending,
        result: None,
        error: None,
        created_at: 1.0,
        updated_at: 5.0,
        started_at: None,
        completed_at: None,
        retry_count: None,
        redecomposition_count: None,
        review_status: None,
        review_iterations: None,
    }
}

pub fn goal_tree(task: &str, nodes: Vec<GoalNode>) -> GoalTree {
    let mut map = GoalNodes::new();
    let root = nodes[0].id.clone();
    for node in nodes {
        map.set(node.id.clone(), node);
    }
    GoalTree {
        root_id: root,
        session_id: "s1".to_string(),
        task_description: js(task),
        nodes: map,
        created_at: 1.0,
        plan_summary: None,
    }
}

/// The first row is the root; every other one is its child.
pub fn flat_tree(rows: &[(&str, &str, &[&str])]) -> GoalTree {
    let root = rows[0].0;
    let nodes = rows
        .iter()
        .map(|(id, task, deps)| goal_node(id, (*id != root).then_some(root), task, deps))
        .collect();
    goal_tree("Test", nodes)
}

pub fn tagged(id: &str, task: &str, provider: &str, deps: &[&str]) -> TaggedGoalNode {
    TaggedGoalNode {
        node: goal_node(id, None, task, deps),
        capability_profile: CapabilityProfile {
            primary: vec![CapabilityTag::CodeGen],
            preference: Preference::Quality,
            confidence: 0.9,
            source: CapabilitySource::Heuristic,
        },
        time_budget_notice: None,
        assigned_provider: Some(provider.to_string()),
        assigned_model: Some("test-model".to_string()),
    }
}

pub fn result(id: &str, status: NodeStatus, output: &str) -> NodeResult {
    NodeResult {
        node_id: id.to_string(),
        status,
        output: js(output),
        blocked_reason: None,
        artifacts: Vec::new(),
        tool_results: Vec::new(),
        provider: "claude".to_string(),
        model: "test".to_string(),
        cost: 0.001,
        duration: 100.0,
        terminal_key: None,
        infrastructure_fault: None,
    }
}

pub fn ok(id: &str) -> NodeResult {
    result(id, NodeStatus::Ok, "done")
}

pub fn change(path: &str) -> FileChange {
    FileChange {
        path: path.to_string(),
        action: FileChangeAction::Modify,
    }
}

/// An `executeNode` from an async closure.
pub fn executor<F, Fut>(run: F) -> ExecuteNode
where
    F: Fn(TaggedGoalNode, AbortSignal) -> Fut + 'static,
    Fut: Future<Output = Result<NodeResult, AppError>> + 'static,
{
    Rc::new(move |node, signal| start(run(node, signal)))
}

/// A promise that never settles.
pub async fn never<T: Clone + 'static>() -> T {
    Task::<T>::pending().await
}

/// `new Promise(resolve => signal.addEventListener("abort", resolve))`.
pub async fn aborted(signal: &AbortSignal) {
    let done: Task<()> = Task::pending();
    if !signal.aborted() {
        let settle = done.clone();
        signal.add_listener(move |_| {
            settle.settle(());
            Ok(())
        });
        done.await;
    }
}

#[derive(Default)]
pub struct Events(pub RefCell<Vec<WorkspaceEvent>>);

impl Emit<WorkspaceEvent> for Events {
    fn emit(&self, event: &WorkspaceEvent) {
        self.0.borrow_mut().push(event.clone());
    }
}

impl Events {
    pub fn all(&self) -> Vec<WorkspaceEvent> {
        self.0.borrow().clone()
    }

    pub fn names(&self) -> Vec<&'static str> {
        use sb_rt::Event;
        self.0.borrow().iter().map(Event::name).collect()
    }
}

pub fn config(parallel: f64, timeout: f64, budget: f64) -> DispatcherConfig {
    DispatcherConfig {
        max_parallel_nodes: parallel,
        node_timeout_ms: timeout,
        max_failure_budget: budget,
        turn_pace_ms: None,
        abandon_grace_ms: None,
    }
}

pub fn options(execute_node: ExecuteNode, config: DispatcherConfig) -> DispatcherOptions {
    DispatcherOptions {
        execute_node,
        config,
        event_emitter: None,
        root_id: None,
        conversation_id: None,
        task_description: None,
        display_task_labels: None,
        on_liveness: None,
    }
}

pub fn dispatcher(execute_node: ExecuteNode, config: DispatcherConfig) -> Rc<SupervisorDispatcher> {
    Rc::new(SupervisorDispatcher::new(options(execute_node, config)))
}

pub async fn dispatch(
    dispatcher: &Rc<SupervisorDispatcher>,
    nodes: Vec<TaggedGoalNode>,
) -> Vec<NodeResult> {
    start(dispatcher.clone().dispatch(nodes, None)).await
}

/// The result of one node.
pub fn of<'a>(results: &'a [NodeResult], id: &str) -> &'a NodeResult {
    results.iter().find(|r| r.node_id == id).unwrap()
}

pub fn sorted_ids(results: &[NodeResult]) -> Vec<String> {
    let mut ids: Vec<String> = results.iter().map(|r| r.node_id.clone()).collect();
    ids.sort();
    ids
}

pub fn out(result: &NodeResult) -> String {
    result.output.to_string_lossy()
}
