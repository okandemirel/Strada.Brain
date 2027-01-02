//! What a run tells the monitor, the canvas, the daemon bus and goal storage about its goal.

use std::cmp::Ordering;

use sb_contracts::AppError;
use sb_contracts::daemon::daemon_events::{
    DaemonEvent, GoalCompleteEvent, GoalFailedEvent, GoalStartedEvent,
};
use sb_contracts::dashboard::workspace_events::{
    AgentDrawAction, AgentDrawShape, CanvasAgentDraw, CanvasLayout, MonitorDag, NarrativeMilestone,
    ProgressNarrative, ShapePosition, WorkspaceEvent, goal_tree_to_dag_payload,
};
use sb_contracts::goals::types::{GoalNode, GoalStatus, GoalTree, ReviewStatus};
use sb_contracts::tasks::orchestrator_contract::ProgressSink;
use sb_contracts::tasks::types::{Task, TaskProgressKind, TaskProgressSignal, TaskProgressUpdate};
use sb_goals::goals::goal_feedback::{FeedbackLanguage, build_goal_narrative_feedback};
use sb_goals::tasks::progress_signals::has_turkish_hint;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::jsre::{self, RegExp};
use sb_js::number::number_to_string;
use sb_log::logger::Level;
use sb_prompt::agents::orchestrator_text_utils::identity::resolve_conversation_scope;
use sb_rt::date_now;

use super::log;
use super::scheduler::BackgroundExecutor;

const SUMMARY_WIDTH: f64 = 320.0;
const SUMMARY_HEIGHT: f64 = 180.0;
const CARD_WIDTH: f64 = 240.0;
const CARD_HEIGHT: f64 = 120.0;
const COLUMN_GAP: f64 = 320.0;
const ROW_GAP: f64 = 180.0;
const SUMMARY_X: f64 = 0.0;
const SUMMARY_Y: f64 = 0.0;

const INTENT: &str = "goal_execution_board";

/// Strip absolute file paths and cut, so that internal details do not leak.
pub(super) fn sanitize_error(error: &JsString, max: usize) -> JsString {
    let path: Vec<u16> = "<path>".encode_utf16().collect();
    let cleaned = match RegExp::from_str(r"\/[^\s:]+", "g") {
        Ok(mut re) => jsre::replace(error.units(), &mut re, &path),
        Err(_) => error.units().to_vec(),
    };
    let cleaned = JsString::from_units(cleaned);
    if cleaned.len() > max {
        let mut cut = cleaned.slice(0, Some(max as i64));
        cut.push_str("…");
        cut
    } else {
        cleaned
    }
}

fn truncate_canvas_text(value: &JsString, max: usize) -> JsString {
    let trimmed = sb_js::trim_units(value.units());
    let space: Vec<u16> = " ".encode_utf16().collect();
    let normalized = match RegExp::from_str(r"\s+", "g") {
        Ok(mut re) => jsre::replace(trimmed, &mut re, &space),
        Err(_) => trimmed.to_vec(),
    };
    let normalized = JsString::from_units(normalized);
    if normalized.len() > max {
        let mut cut = normalized.slice(0, Some(max as i64 - 1));
        cut.push_str("…");
        cut
    } else {
        normalized
    }
}

fn canvas_status(node: &GoalNode) -> &'static str {
    if matches!(
        node.review_status,
        Some(ReviewStatus::SpecReview | ReviewStatus::QualityReview)
    ) {
        return "verifying";
    }
    match node.status {
        GoalStatus::Executing => "running",
        GoalStatus::Completed => "done",
        GoalStatus::Failed => "failed",
        GoalStatus::Skipped => "skipped",
        _ => "pending",
    }
}

fn canvas_priority(node: &GoalNode) -> &'static str {
    match canvas_status(node) {
        "failed" => "critical",
        "running" | "verifying" => "high",
        "done" | "skipped" => "low",
        _ => "medium",
    }
}

fn props(entries: Vec<(&str, Value)>) -> Object {
    let mut object = Object::new();
    for (key, value) in entries {
        object.insert(key, value);
    }
    object
}

fn feedback_of(
    tree: &GoalTree,
    prompt: &JsString,
) -> Result<sb_goals::goals::goal_feedback::GoalNarrativeFeedback, AppError> {
    build_goal_narrative_feedback(tree, Some(prompt)).map_err(|e| AppError::new(e.message))
}

fn language(language: FeedbackLanguage) -> &'static str {
    match language {
        FeedbackLanguage::Tr => "tr",
        FeedbackLanguage::En => "en",
    }
}

pub(super) fn goal_progress_signal(
    task: &Task,
    tree: &GoalTree,
) -> Result<TaskProgressUpdate, AppError> {
    let feedback = feedback_of(tree, &task.prompt)?;
    let mut message = JsString::from(
        format!(
            "Goal plan ready: {} ",
            number_to_string(feedback.milestone.total)
        )
        .as_str(),
    );
    message.push_str(feedback.milestone.label);
    Ok(TaskProgressUpdate::Signal(signal(
        TaskProgressKind::Goal,
        message,
        feedback.narrative,
    )))
}

pub(super) fn signal(
    kind: TaskProgressKind,
    message: JsString,
    user_summary: JsString,
) -> TaskProgressSignal {
    TaskProgressSignal {
        kind,
        message,
        user_summary: Some(user_summary),
        reason: None,
        files: None,
        tool_names: None,
        delegation_type: None,
    }
}

pub(super) fn kickoff_progress_signal(task: &Task) -> TaskProgressUpdate {
    let summary = if has_turkish_hint(&task.prompt) {
        "Aşama: inceleme. Son aksiyon: ilgili kanıtlar üzerinde hızlı bir ilk tarama başlattım. Sıradaki adım: ilk somut müdahale noktasını çıkaracağım."
    } else {
        "Stage: inspection. Last action: I started a quick first pass over the relevant evidence. Next: I'll line up the first concrete intervention point."
    };
    TaskProgressUpdate::Signal(signal(
        TaskProgressKind::Analysis,
        "Task started".into(),
        summary.into(),
    ))
}

pub(super) fn conversation_scope(task: &Task) -> String {
    resolve_conversation_scope(&task.chat_id, task.conversation_id.as_deref())
}

/// `task.monitorScope?.trim() || undefined`.
pub(super) fn monitor_scope(task: &Task) -> Option<String> {
    task.monitor_scope
        .as_deref()
        .map(sb_js::trim)
        .filter(|scope| !scope.is_empty())
        .map(str::to_owned)
}

/// The scope a goal's board goes out under.
fn goal_board_scope(task: &Task) -> String {
    monitor_scope(task).unwrap_or_else(|| conversation_scope(task))
}

/// `id || undefined` of an optional field spread into an event.
fn present(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_owned())
}

fn summary_shape(
    task: &Task,
    tree: &GoalTree,
    status_line: Option<JsString>,
) -> Result<AgentDrawShape, AppError> {
    let feedback = feedback_of(tree, &task.prompt)?;
    let mut progress = JsString::from(
        format!(
            "Progress: {}/{} ",
            number_to_string(feedback.milestone.current),
            number_to_string(feedback.milestone.total)
        )
        .as_str(),
    );
    progress.push_str(feedback.milestone.label);
    let mut lines = vec![
        truncate_canvas_text(&tree.task_description, 96),
        JsString::new(),
        progress,
        feedback.narrative,
    ];
    if let Some(status) = status_line.filter(|s| !s.is_empty()) {
        lines.push(JsString::new());
        lines.push(status);
    }
    let mut content = JsString::new();
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            content.push_str("\n");
        }
        content.push(line);
    }
    Ok(AgentDrawShape {
        id: format!("goal-summary-{}", tree.root_id),
        r#type: Some("note-block".to_owned()),
        position: Some(ShapePosition {
            x: SUMMARY_X,
            y: SUMMARY_Y,
        }),
        props: props(vec![
            ("w", SUMMARY_WIDTH.into()),
            ("h", SUMMARY_HEIGHT.into()),
            ("color", "#7dd3fc".into()),
            ("content", Value::String(content)),
        ]),
        connections: None,
    })
}

fn positions(tree: &GoalTree) -> hashlink::LinkedHashMap<String, ShapePosition> {
    let mut by_depth: Vec<(f64, Vec<&GoalNode>)> = Vec::new();
    for (_, node) in tree.nodes.iter() {
        if node.id == tree.root_id {
            continue;
        }
        match by_depth.iter_mut().find(|(depth, _)| *depth == node.depth) {
            Some((_, bucket)) => bucket.push(node),
            None => by_depth.push((node.depth, vec![node])),
        }
    }
    by_depth.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal));
    let mut out = hashlink::LinkedHashMap::new();
    for (depth, mut nodes) in by_depth {
        nodes.sort_by(|a, b| {
            sb_js::locale_compare(&a.task.to_string_lossy(), &b.task.to_string_lossy())
        });
        let centered = ((nodes.len() as f64 - 1.0) * ROW_GAP) / 2.0;
        for (index, node) in nodes.iter().enumerate() {
            out.insert(
                node.id.to_string(),
                ShapePosition {
                    x: SUMMARY_X + (depth * COLUMN_GAP),
                    y: SUMMARY_Y + (index as f64 * ROW_GAP) - centered,
                },
            );
        }
    }
    out
}

fn node_shape(node: &GoalNode, position: Option<ShapePosition>) -> AgentDrawShape {
    AgentDrawShape {
        id: format!("goal-task-{}", node.id),
        r#type: Some("task-card".to_owned()),
        position,
        props: props(vec![
            ("w", CARD_WIDTH.into()),
            ("h", CARD_HEIGHT.into()),
            ("title", Value::String(truncate_canvas_text(&node.task, 72))),
            ("status", canvas_status(node).into()),
            ("priority", canvas_priority(node).into()),
        ]),
        connections: None,
    }
}

impl BackgroundExecutor {
    fn emit_workspace(&self, event: WorkspaceEvent) {
        let bus = self.workspace_bus.borrow().clone();
        if let Some(bus) = bus {
            bus.emit(&event);
        }
    }

    pub(super) fn emit_narrative(
        &self,
        task: &Task,
        tree: &GoalTree,
        node_id: Option<&str>,
    ) -> Result<(), AppError> {
        if self.workspace_bus.borrow().is_none() {
            return Ok(());
        }
        let feedback = feedback_of(tree, &task.prompt)?;
        // The narrative is the request reworded: it names the scope the board went out under.
        let scope = goal_board_scope(task);
        self.emit_workspace(WorkspaceEvent::ProgressNarrative(ProgressNarrative {
            node_id: node_id.map(str::to_owned),
            conversation_id: present(&scope),
            narrative: feedback.narrative,
            lang: language(feedback.language).to_owned(),
            milestone: Some(NarrativeMilestone {
                current: feedback.milestone.current,
                total: feedback.milestone.total,
                label: feedback.milestone.label.into(),
            }),
        }));
        Ok(())
    }

    pub(super) fn begin_goal_execution(
        &self,
        task: &Task,
        tree: &GoalTree,
        on_progress: &ProgressSink,
    ) -> Result<(), AppError> {
        sb_log::get_logger().map_err(|e| AppError::new(e.to_string()))?;
        if let Some(manager) = self.manager() {
            manager.attach_goal_root(&task.id, &tree.root_id.to_string())?;
        }
        on_progress(goal_progress_signal(task, tree)?)?;
        self.emit_narrative(task, tree, None)?;
        self.emit_canvas_snapshot(task, tree)?;

        let conversation = conversation_scope(task);
        // A sub-goal's decomposition grows the parent episode.
        let monitor = monitor_scope(task);
        let emitted = monitor.clone().unwrap_or_else(|| conversation.clone());
        let lifecycle = self.monitor_lifecycle.borrow().clone();
        if let Some(lifecycle) = lifecycle {
            lifecycle.goal_decomposed(conversation, tree.clone(), monitor)?;
        } else if self.workspace_bus.borrow().is_some() {
            let payload = goal_tree_to_dag_payload(tree, Some(&emitted));
            self.emit_workspace(WorkspaceEvent::MonitorDagInit(MonitorDag {
                root_id: payload.root_id,
                nodes: payload.nodes,
                edges: payload.edges,
                conversation_id: payload.conversation_id,
            }));
        }

        if let Some(bus) = &self.daemon_event_bus {
            bus.emit(&DaemonEvent::GoalStarted(GoalStartedEvent {
                root_id: tree.root_id.to_string(),
                task_description: tree.task_description.clone(),
                conversation_id: Some(emitted),
                node_count: tree.nodes.len() as f64 - 1.0,
                estimated_minutes: None,
                timestamp: date_now(),
            }));
        }

        if let Some(storage) = &self.goal_storage
            && let Err(error) = storage.upsert_tree(tree, Some("executing"))
        {
            log::log(
                Level::Debug,
                "Goal tree initial persistence failed",
                &[("error", error.to_string().into())],
            );
        }
        Ok(())
    }

    fn emit_canvas_snapshot(&self, task: &Task, tree: &GoalTree) -> Result<(), AppError> {
        if self.workspace_bus.borrow().is_none() {
            return Ok(());
        }
        let positions = positions(tree);
        let scope = goal_board_scope(task);
        let mut shapes = vec![summary_shape(task, tree, None)?];
        shapes.extend(
            tree.nodes
                .iter()
                .map(|(_, node)| node)
                .filter(|node| node.id != tree.root_id)
                .map(|node| node_shape(node, positions.get(&node.id.to_string()).cloned())),
        );
        self.emit_workspace(WorkspaceEvent::CanvasAgentDraw(CanvasAgentDraw {
            action: AgentDrawAction::Draw,
            shapes,
            layout: Some(CanvasLayout::Flow),
            viewport: None,
            intent: Some(INTENT.into()),
            auto_switch: Some(false),
            conversation_id: Some(scope),
        }));
        Ok(())
    }

    fn emit_board_update(
        &self,
        task: &Task,
        tree: &GoalTree,
        status: JsString,
    ) -> Result<(), AppError> {
        if self.workspace_bus.borrow().is_none() {
            return Ok(());
        }
        let shapes = vec![summary_shape(task, tree, Some(status))?];
        self.emit_workspace(WorkspaceEvent::CanvasAgentDraw(CanvasAgentDraw {
            action: AgentDrawAction::Update,
            shapes,
            layout: None,
            viewport: None,
            intent: Some(INTENT.into()),
            auto_switch: Some(false),
            conversation_id: Some(goal_board_scope(task)),
        }));
        Ok(())
    }

    pub(super) fn complete_goal_execution(
        &self,
        task: &Task,
        tree: &GoalTree,
        duration_ms: f64,
        success_count: f64,
    ) -> Result<(), AppError> {
        sb_log::get_logger().map_err(|e| AppError::new(e.to_string()))?;
        if let Some(storage) = &self.goal_storage
            && let Err(error) = storage.update_tree_status(&tree.root_id.to_string(), "completed")
        {
            log::log(
                Level::Debug,
                "Goal tree completion persistence failed",
                &[("error", error.to_string().into())],
            );
        }
        if let Some(bus) = &self.daemon_event_bus {
            bus.emit(&DaemonEvent::GoalComplete(GoalCompleteEvent {
                // The owner, so that the notification reaches the chat that started it.
                chat_id: present(&task.chat_id),
                channel_type: present(&task.channel_type),
                root_id: tree.root_id.to_string(),
                task_description: tree.task_description.clone(),
                duration_ms,
                success_count,
                failure_count: 0.0,
                timestamp: date_now(),
            }));
        }
        self.emit_board_update(task, tree, "Status: completed".into())
    }

    pub(super) fn fail_goal_execution(
        &self,
        task: &Task,
        tree: &GoalTree,
        error: &JsString,
        failure_count: f64,
    ) -> Result<(), AppError> {
        sb_log::get_logger().map_err(|e| AppError::new(e.to_string()))?;
        if let Some(storage) = &self.goal_storage
            && let Err(error) = storage.update_tree_status(&tree.root_id.to_string(), "failed")
        {
            log::log(
                Level::Debug,
                "Goal tree failure persistence failed",
                &[("error", error.to_string().into())],
            );
        }
        if let Some(bus) = &self.daemon_event_bus {
            bus.emit(&DaemonEvent::GoalFailed(GoalFailedEvent {
                chat_id: present(&task.chat_id),
                channel_type: present(&task.channel_type),
                root_id: tree.root_id.to_string(),
                error: error.clone(),
                failure_count,
                timestamp: date_now(),
            }));
        }
        let mut status = JsString::from("Blocked: ");
        status.push(&sanitize_error(error, 120));
        self.emit_board_update(task, tree, status)
    }
}
