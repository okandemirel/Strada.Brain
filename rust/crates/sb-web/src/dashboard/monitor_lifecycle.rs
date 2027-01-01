//! `dashboard/monitor-lifecycle.ts`: the monitor's episodes. An episode is one board for one
//! logical task; it persists across the requests that belong to it and rolls over to a fresh
//! board once the active task has gone terminal.
//!
//! A `monitor_scope` overrides the request's own conversation scope both as the episode's key
//! and as the emitted `conversationId`, so that a worker or sub-goal run rolls up into the
//! parent goal's board.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::{
    DagEdge, DagNodeShape, DagPayload, MonitorDag, MonitorPhase, MonitorTaskUpdate, WorkspaceEvent,
    goal_tree_to_dag_payload,
};
use sb_contracts::goals::types::GoalTree;
use sb_contracts::traits::MonitorSink;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::{Meta, get_logger_safe};

use super::episode_goal_roots::episode_goal_roots_for;

const MAX_TASK_LABEL: usize = 200;

// Bound the per-scope episode map; the oldest entry is dropped.
const MAX_EPISODES: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DagKind {
    /// The single card, or the plain loop's step DAG.
    Simple,
    /// A decomposed goal tree, whose statuses come from `goal:status-changed`.
    GoalTree,
}

/// The live plain-loop step DAG.
struct StepDag {
    nodes: Vec<DagNodeShape>,
    active_step_node_id: Option<String>,
}

struct Episode {
    /// The board's root id (`ep-<uuid>`).
    episode_id: String,
    /// The in-flight single-node cards, in start order; a request's settle pops the latest.
    simple_node_ids: Vec<String>,
    /// Kept, not deleted, so that the next request sees it and rolls over.
    terminal: bool,
    dag_kind: DagKind,
    step_dag: Option<StepDag>,
}

fn random_uuid() -> String {
    let mut bytes = [0u8; 16];
    // Node's `randomUUID` does not fail; neither does this on a system that runs it.
    let _ = getrandom::fill(&mut bytes);
    sb_js::uuid_v4(bytes)
}

fn truncate(text: impl Into<JsString>, max: usize) -> JsString {
    let text = text.into();
    if text.len() <= max {
        return text;
    }
    let mut cut = text.slice(0, Some(max as i64));
    cut.push_str("…");
    cut
}

fn log_meta(entries: &[(&str, Value)]) -> Option<Meta> {
    Some(
        entries
            .iter()
            .map(|(key, value)| (*key, value.clone()))
            .collect(),
    )
}

fn info(message: &str, entries: &[(&str, Value)]) {
    let _ = get_logger_safe().info(message, log_meta(entries));
}

fn debug(message: &str, entries: &[(&str, Value)]) {
    let _ = get_logger_safe().debug(message, log_meta(entries));
}

fn step_card(id: &str, task: JsString, depends_on: Vec<String>) -> DagNodeShape {
    DagNodeShape {
        id: id.to_owned(),
        task,
        status: "executing".to_owned(),
        review_status: "none".to_owned(),
        depth: 1.0,
        depends_on,
    }
}

fn task_update(
    root_id: &str,
    node_id: &str,
    status: &str,
    conversation_id: Option<String>,
) -> MonitorTaskUpdate {
    MonitorTaskUpdate {
        root_id: root_id.to_owned(),
        node_id: node_id.to_owned(),
        status: status.to_owned(),
        output: None,
        error: None,
        review_status: None,
        agent_id: None,
        phase: None,
        progress: None,
        elapsed: None,
        started_at: None,
        completed_at: None,
        conversation_id,
    }
}

type EpisodeRef = Rc<RefCell<Episode>>;

/// `createMonitorLifecycle(workspaceBus)`.
pub struct MonitorLifecycle {
    bus: WorkspaceBus,
    /// One entry per scope. No borrow of an entry is held while an event is emitted: a
    /// listener may come back.
    episodes: RefCell<LinkedHashMap<String, EpisodeRef>>,
}

fn resolve_scope_key(conversation_scope: &str, monitor_scope: Option<&str>) -> String {
    match monitor_scope.map(sb_js::trim) {
        Some(scope) if !scope.is_empty() => scope.to_owned(),
        _ => conversation_scope.to_owned(),
    }
}

impl MonitorLifecycle {
    pub fn new(workspace_bus: WorkspaceBus) -> Self {
        Self {
            bus: workspace_bus,
            episodes: RefCell::default(),
        }
    }

    fn episode(&self, scope_key: &str) -> Option<EpisodeRef> {
        self.episodes.borrow().get(scope_key).cloned()
    }

    /// The active episode of a scope, a fresh one when there is none or it is terminal.
    fn resolve_episode(&self, scope_key: &str) -> EpisodeRef {
        if let Some(existing) = self.episode(scope_key)
            && !existing.borrow().terminal
        {
            return existing;
        }
        let mut episodes = self.episodes.borrow_mut();
        // The stale entry goes first, so that the insert below is the newest.
        episodes.remove(scope_key);
        while episodes.len() >= MAX_EPISODES {
            episodes.pop_front();
        }
        let fresh = Rc::new(RefCell::new(Episode {
            episode_id: format!("ep-{}", random_uuid()),
            simple_node_ids: Vec::new(),
            terminal: false,
            dag_kind: DagKind::Simple,
            step_dag: None,
        }));
        episodes.insert(scope_key.to_owned(), fresh.clone());
        fresh
    }

    /// A goal tree's payload under the episode's root, so that decomposition grows this board.
    fn with_episode_root(&self, payload: DagPayload, episode: Option<&EpisodeRef>) -> MonitorDag {
        let episode_id = episode.map(|e| e.borrow().episode_id.clone());
        // Which goal tree the board now shows, for a move sent with the episode id.
        if let Some(episode_id) = &episode_id {
            episode_goal_roots_for(&self.bus).link(episode_id, &payload.root_id);
        }
        MonitorDag {
            root_id: episode_id.unwrap_or(payload.root_id),
            nodes: payload.nodes,
            edges: payload.edges,
            conversation_id: payload.conversation_id,
        }
    }

    fn emit_start_card(&self, episode: &EpisodeRef, user_message: JsString, emitted_scope: &str) {
        let node_id = format!("req-{}", random_uuid());
        let root_id = {
            let mut episode = episode.borrow_mut();
            episode.simple_node_ids.push(node_id.clone());
            episode.episode_id.clone()
        };
        let node = step_card(&node_id, truncate(user_message, MAX_TASK_LABEL), Vec::new());
        self.bus.emit(&WorkspaceEvent::MonitorDagInit(MonitorDag {
            root_id,
            nodes: vec![node],
            edges: Vec::new(),
            conversation_id: Some(emitted_scope.to_owned()),
        }));
    }

    /// Settle the most recent in-flight card of an episode.
    fn settle_latest_card(&self, episode: &EpisodeRef, emitted_scope: &str, failed: bool) {
        let (node_id, root_id) = {
            let mut episode = episode.borrow_mut();
            (episode.simple_node_ids.pop(), episode.episode_id.clone())
        };
        let Some(node_id) = node_id.filter(|id| !id.is_empty()) else {
            return;
        };
        self.bus
            .emit(&WorkspaceEvent::MonitorTaskUpdate(task_update(
                &root_id,
                &node_id,
                if failed { "failed" } else { "completed" },
                Some(emitted_scope.to_owned()),
            )));
    }

    /// A step's status in memory only: the next `dag_init` carries it.
    fn set_step_status(episode: &mut Episode, node_id: &str, status: &str) {
        if let Some(dag) = &mut episode.step_dag
            && let Some(node) = dag.nodes.iter_mut().find(|n| n.id == node_id)
        {
            node.status = status.to_owned();
        }
    }

    /// Settle the in-flight step node at the end of a run, once.
    fn settle_active_step_node(&self, episode: &EpisodeRef, emitted_scope: &str, failed: bool) {
        let status = if failed { "failed" } else { "completed" };
        let (node_id, root_id) = {
            let mut episode = episode.borrow_mut();
            let Some(node_id) = episode
                .step_dag
                .as_mut()
                .and_then(|dag| dag.active_step_node_id.take())
            else {
                return;
            };
            Self::set_step_status(&mut episode, &node_id, status);
            (node_id, episode.episode_id.clone())
        };
        let mut update = task_update(&root_id, &node_id, status, Some(emitted_scope.to_owned()));
        update.phase = Some(MonitorPhase::Observing);
        update.completed_at = Some(sb_rt::date_now());
        self.bus.emit(&WorkspaceEvent::MonitorTaskUpdate(update));
    }

    /// The episode's single-node card for this request, minting the episode when needed.
    pub fn request_start(
        &self,
        conversation_scope: &str,
        user_message: JsString,
        monitor_scope: Option<&str>,
    ) {
        let scope_key = resolve_scope_key(conversation_scope, monitor_scope);
        let prior = self.episode(&scope_key);
        let prior = prior.map(|p| {
            let p = p.borrow();
            (p.terminal, p.episode_id.clone())
        });
        let episode = self.resolve_episode(&scope_key);
        let mut entries: Vec<(&str, Value)> = vec![
            ("scopeKey", scope_key.clone().into()),
            ("episodeId", episode.borrow().episode_id.clone().into()),
            (
                "minted",
                prior.as_ref().is_none_or(|(terminal, _)| *terminal).into(),
            ),
        ];
        if let Some((true, rolled_over)) = prior {
            entries.push(("rolledOverFrom", rolled_over.into()));
        }
        info("Monitor episode request-start", &entries);
        self.emit_start_card(&episode, user_message, &scope_key);
    }

    /// A worker's card on an already open episode; never mints one.
    pub fn join_episode(
        &self,
        conversation_scope: &str,
        user_message: JsString,
        monitor_scope: Option<&str>,
    ) {
        let scope_key = resolve_scope_key(conversation_scope, monitor_scope);
        let episode = self.episode(&scope_key);
        let open = episode.as_ref().filter(|e| !e.borrow().terminal);
        let mut entries: Vec<(&str, Value)> = vec![("scopeKey", scope_key.clone().into())];
        if let Some(episode) = &episode {
            entries.push(("episodeId", episode.borrow().episode_id.clone().into()));
        }
        entries.push(("joined", open.is_some().into()));
        info("Monitor episode join", &entries);
        if let Some(episode) = open {
            self.emit_start_card(episode, user_message, &scope_key);
        }
    }

    /// The decomposed goal tree takes the place of the simple card.
    pub fn goal_decomposed(
        &self,
        conversation_scope: &str,
        goal_tree: &GoalTree,
        monitor_scope: Option<&str>,
    ) {
        let scope_key = resolve_scope_key(conversation_scope, monitor_scope);
        let episode = self.episode(&scope_key);
        if let Some(episode) = &episode {
            // The card being decomposed is superseded, not failed.
            self.settle_latest_card(episode, &scope_key, false);
            episode.borrow_mut().dag_kind = DagKind::GoalTree;
        }
        let payload = goal_tree_to_dag_payload(goal_tree, Some(&scope_key));
        let mut entries: Vec<(&str, Value)> = vec![("scopeKey", scope_key.into())];
        if let Some(episode) = &episode {
            entries.push(("episodeId", episode.borrow().episode_id.clone().into()));
        }
        entries.push(("goalRootId", payload.root_id.clone().into()));
        entries.push(("nodeCount", Value::Number(payload.nodes.len() as f64)));
        info("Monitor episode goal-decomposed", &entries);
        let dag = self.with_episode_root(payload, episode.as_ref());
        self.bus.emit(&WorkspaceEvent::MonitorDagInit(dag));
    }

    pub fn goal_restructured(
        &self,
        conversation_scope: &str,
        goal_tree: &GoalTree,
        monitor_scope: Option<&str>,
    ) {
        let scope_key = resolve_scope_key(conversation_scope, monitor_scope);
        let episode = self.episode(&scope_key);
        if let Some(episode) = &episode {
            episode.borrow_mut().dag_kind = DagKind::GoalTree;
        }
        let payload = goal_tree_to_dag_payload(goal_tree, Some(&scope_key));
        let dag = self.with_episode_root(payload, episode.as_ref());
        self.bus.emit(&WorkspaceEvent::MonitorDagRestructure(dag));
    }

    /// Settle the request's card and mark the episode terminal.
    pub fn request_end(&self, conversation_scope: &str, failed: bool, monitor_scope: Option<&str>) {
        let scope_key = resolve_scope_key(conversation_scope, monitor_scope);
        let Some(episode) = self.episode(&scope_key) else {
            debug(
                "Monitor episode request-end without an active episode",
                &[("scopeKey", scope_key.into())],
            );
            return;
        };
        info(
            "Monitor episode terminal",
            &[
                ("scopeKey", scope_key.clone().into()),
                ("episodeId", episode.borrow().episode_id.clone().into()),
                ("failed", failed.into()),
            ],
        );
        self.settle_latest_card(&episode, &scope_key, failed);
        self.settle_active_step_node(&episode, &scope_key, failed);
        episode.borrow_mut().terminal = true;
    }

    /// Settle a joined card without closing the episode.
    pub fn join_episode_end(
        &self,
        conversation_scope: &str,
        failed: bool,
        monitor_scope: Option<&str>,
    ) {
        let scope_key = resolve_scope_key(conversation_scope, monitor_scope);
        let Some(episode) = self.episode(&scope_key) else {
            return;
        };
        debug(
            "Monitor episode joined-card settled",
            &[
                ("scopeKey", scope_key.clone().into()),
                ("episodeId", episode.borrow().episode_id.clone().into()),
                ("failed", failed.into()),
            ],
        );
        self.settle_latest_card(&episode, &scope_key, failed);
        self.settle_active_step_node(&episode, &scope_key, failed);
    }

    /// The live step DAG of a plain loop, under an open episode that no goal tree owns.
    pub fn step_batch(
        &self,
        conversation_scope: &str,
        batch_index: f64,
        tool_label: &str,
        monitor_scope: Option<&str>,
        prior_batch_failed: Option<bool>,
    ) {
        let scope_key = resolve_scope_key(conversation_scope, monitor_scope);
        let Some(episode) = self.episode(&scope_key) else {
            return;
        };
        let (terminal, kind, episode_id) = {
            let episode = episode.borrow();
            (
                episode.terminal,
                episode.dag_kind,
                episode.episode_id.clone(),
            )
        };
        if terminal {
            return;
        }
        if kind != DagKind::Simple {
            debug(
                "Monitor plain-loop step suppressed (goal-tree board)",
                &[
                    ("scopeKey", scope_key.into()),
                    ("episodeId", episode_id.into()),
                ],
            );
            return;
        }
        let node_id = format!("step-{}", sb_js::number::number_to_string(batch_index));

        if episode.borrow().step_dag.is_none() {
            // The first batch supersedes the simple card.
            self.settle_latest_card(&episode, &scope_key, false);
            let node = step_card(&node_id, truncate(tool_label, MAX_TASK_LABEL), Vec::new());
            episode.borrow_mut().step_dag = Some(StepDag {
                nodes: vec![node],
                active_step_node_id: Some(node_id.clone()),
            });
        } else {
            let mut episode = episode.borrow_mut();
            let prior = episode
                .step_dag
                .as_ref()
                .and_then(|dag| dag.active_step_node_id.clone());
            if let Some(prior) = prior.filter(|prior| *prior != node_id) {
                // A finished attempt is not a successful one.
                let status = if prior_batch_failed == Some(true) {
                    "failed"
                } else {
                    "completed"
                };
                Self::set_step_status(&mut episode, &prior, status);
            }
            if let Some(dag) = &mut episode.step_dag {
                if !dag.nodes.iter().any(|n| n.id == node_id) {
                    let previous = dag.nodes.last().map(|n| n.id.clone());
                    dag.nodes.push(step_card(
                        &node_id,
                        truncate(tool_label, MAX_TASK_LABEL),
                        previous.into_iter().collect(),
                    ));
                }
                dag.active_step_node_id = Some(node_id.clone());
            }
        }

        let nodes = episode
            .borrow()
            .step_dag
            .as_ref()
            .map(|dag| dag.nodes.clone())
            .unwrap_or_default();
        debug(
            "Monitor plain-loop step batch",
            &[
                ("scopeKey", scope_key.clone().into()),
                ("episodeId", episode_id.clone().into()),
                ("nodeId", node_id.into()),
                ("stepCount", Value::Number(nodes.len() as f64)),
            ],
        );
        let edges = nodes
            .iter()
            .flat_map(|n| {
                n.depends_on.iter().map(|dep| DagEdge {
                    source: dep.clone(),
                    target: n.id.clone(),
                })
            })
            .collect();
        self.bus.emit(&WorkspaceEvent::MonitorDagInit(MonitorDag {
            root_id: episode_id,
            nodes,
            edges,
            conversation_id: Some(scope_key),
        }));
    }
}

#[async_trait::async_trait(?Send)]
impl MonitorSink for MonitorLifecycle {
    fn request_start(
        &self,
        conversation_scope: String,
        user_message: JsString,
        monitor_scope: Option<String>,
    ) -> Result<(), AppError> {
        MonitorLifecycle::request_start(
            self,
            &conversation_scope,
            user_message,
            monitor_scope.as_deref(),
        );
        Ok(())
    }

    fn join_episode(
        &self,
        conversation_scope: String,
        user_message: JsString,
        monitor_scope: Option<String>,
    ) -> Result<(), AppError> {
        MonitorLifecycle::join_episode(
            self,
            &conversation_scope,
            user_message,
            monitor_scope.as_deref(),
        );
        Ok(())
    }

    fn goal_decomposed(
        &self,
        conversation_scope: String,
        goal_tree: GoalTree,
        monitor_scope: Option<String>,
    ) -> Result<(), AppError> {
        MonitorLifecycle::goal_decomposed(
            self,
            &conversation_scope,
            &goal_tree,
            monitor_scope.as_deref(),
        );
        Ok(())
    }

    fn goal_restructured(
        &self,
        conversation_scope: String,
        goal_tree: GoalTree,
        monitor_scope: Option<String>,
    ) -> Result<(), AppError> {
        MonitorLifecycle::goal_restructured(
            self,
            &conversation_scope,
            &goal_tree,
            monitor_scope.as_deref(),
        );
        Ok(())
    }

    fn request_end(
        &self,
        conversation_scope: String,
        failed: Option<bool>,
        monitor_scope: Option<String>,
    ) -> Result<(), AppError> {
        MonitorLifecycle::request_end(
            self,
            &conversation_scope,
            failed.unwrap_or(false),
            monitor_scope.as_deref(),
        );
        Ok(())
    }

    fn join_episode_end(
        &self,
        conversation_scope: String,
        failed: Option<bool>,
        monitor_scope: Option<String>,
    ) -> Result<(), AppError> {
        MonitorLifecycle::join_episode_end(
            self,
            &conversation_scope,
            failed.unwrap_or(false),
            monitor_scope.as_deref(),
        );
        Ok(())
    }

    fn step_batch(
        &self,
        conversation_scope: String,
        batch_index: f64,
        tool_label: String,
        monitor_scope: Option<String>,
        prior_batch_failed: Option<bool>,
    ) -> Result<(), AppError> {
        MonitorLifecycle::step_batch(
            self,
            &conversation_scope,
            batch_index,
            &tool_label,
            monitor_scope.as_deref(),
            prior_batch_failed,
        );
        Ok(())
    }
}
