//! `dashboard/workspace-events.ts`: the DAG payload of the monitor, and the workspace events.
//! The event map is [`WorkspaceEvent`]; its bus is `WorkspaceBus`.

use std::collections::HashSet;

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::Event;

use crate::goals::types::{GoalTree, ReviewStatus};
use crate::str_union::str_union;

#[derive(Clone, Debug, PartialEq)]
pub struct DagNodeShape {
    pub id: String,
    pub task: JsString,
    pub status: String,
    pub review_status: String,
    pub depth: f64,
    pub depends_on: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DagEdge {
    pub source: String,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DagPayload {
    pub root_id: String,
    pub nodes: Vec<DagNodeShape>,
    pub edges: Vec<DagEdge>,
    /// The conversation this request root belongs to.
    pub conversation_id: Option<String>,
}

const MAX_TASK_LABEL_LENGTH: usize = 200;

/// A goal tree as the monitor shows it: the root and every node with children are left out, as
/// the supervisor dispatches the leaves. An empty `conversation_id` is left out too.
pub fn goal_tree_to_dag_payload(goal_tree: &GoalTree, conversation_id: Option<&str>) -> DagPayload {
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let has_children: HashSet<&str> = goal_tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.parent_id.as_deref())
        .collect();
    for (id, node) in goal_tree.nodes.iter() {
        if *id == goal_tree.root_id || has_children.contains(id.as_str()) {
            continue;
        }
        let task = if node.task.len() > MAX_TASK_LABEL_LENGTH {
            let mut cut = node.task.slice(0, Some(MAX_TASK_LABEL_LENGTH as i64));
            cut.push_str("…");
            cut
        } else {
            node.task.clone()
        };
        nodes.push(DagNodeShape {
            id: id.clone(),
            task,
            status: node.status.as_str().to_owned(),
            review_status: node
                .review_status
                .as_ref()
                .map_or("none", ReviewStatus::as_str)
                .to_owned(),
            depth: node.depth,
            depends_on: node.depends_on.clone(),
        });
        edges.extend(node.depends_on.iter().map(|dep| DagEdge {
            source: dep.clone(),
            target: id.clone(),
        }));
    }
    DagPayload {
        root_id: goal_tree.root_id.clone(),
        nodes,
        edges,
        conversation_id: conversation_id.filter(|c| !c.is_empty()).map(str::to_owned),
    }
}

str_union!(MonitorPhase {
    Planning = "planning",
    Acting = "acting",
    Observing = "observing",
    Reflecting = "reflecting",
});

str_union!(ReviewType {
    SpecReview = "spec_review",
    QualityReview = "quality_review",
});

str_union!(GateType {
    ReviewStuck = "review_stuck",
    FailureBudget = "failure_budget",
    UserApproval = "user_approval",
});

str_union!(GateAction {
    Approve = "approve",
    Skip = "skip",
});

str_union!(CanvasLayout {
    Auto = "auto",
    Grid = "grid",
    Tree = "tree",
    Flow = "flow",
});

str_union!(TouchedStatus {
    Modified = "modified",
    New = "new",
    Deleted = "deleted",
});

str_union!(Severity {
    Error = "error",
    Warning = "warning",
    Info = "info",
});

str_union!(SubstepStatus {
    Active = "active",
    Done = "done",
    Skipped = "skipped",
});

str_union!(AgentDrawAction {
    Draw = "draw",
    Update = "update",
    Clear = "clear",
    Annotate = "annotate",
    Highlight = "highlight",
});

str_union!(CanvasFeedbackAction {
    Select = "select",
    Delete = "delete",
    Annotate = "annotate",
    Connect = "connect",
});

#[derive(Clone, Debug, PartialEq)]
pub struct TaskProgress {
    pub current: f64,
    pub total: f64,
    pub unit: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorTaskUpdate {
    pub root_id: String,
    pub node_id: String,
    pub status: String,
    /// The node's own output, when the emitter carries it beside the declared members.
    pub output: Option<JsString>,
    pub error: Option<JsString>,
    pub review_status: Option<String>,
    pub agent_id: Option<String>,
    pub phase: Option<MonitorPhase>,
    pub progress: Option<TaskProgress>,
    pub elapsed: Option<f64>,
    pub started_at: Option<f64>,
    pub completed_at: Option<f64>,
    pub conversation_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorDag {
    pub root_id: String,
    pub nodes: Vec<DagNodeShape>,
    pub edges: Vec<DagEdge>,
    pub conversation_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReviewIssue {
    pub file: Option<String>,
    pub line: Option<f64>,
    pub message: JsString,
    pub severity: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorReviewResult {
    pub root_id: String,
    pub node_id: String,
    pub review_type: ReviewType,
    pub passed: bool,
    pub issues: Vec<ReviewIssue>,
    pub iteration: f64,
    pub max_iterations: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorAgentActivity {
    pub task_id: Option<String>,
    pub action: String,
    pub tool: Option<String>,
    pub detail: JsString,
    pub timestamp: f64,
    pub conversation_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorGateRequest {
    pub root_id: String,
    pub node_id: String,
    pub gate_type: GateType,
    pub message: JsString,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorGateResponse {
    /// The body's `rootId` as text.
    pub root_id: String,
    /// The body's `rootId` as it was sent when it is not that text (the original
    /// passes on whatever the body held).
    pub root_id_sent: Option<Value>,
    pub node_id: String,
    pub action: GateAction,
    pub source: String,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorTaskRef {
    pub root_id: Option<String>,
    pub node_id: Option<String>,
    pub task_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorMoveTask {
    pub root_id: Option<String>,
    pub task_id: Option<String>,
    pub node_id: Option<String>,
    pub from_column: Option<String>,
    pub to_column: Option<String>,
    pub new_status: Option<String>,
    pub new_review_status: Option<String>,
    /// Read as the fallback of `new_review_status`; not a declared member.
    pub review_status: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasShape {
    pub r#type: String,
    pub id: String,
    pub props: Object,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasShapesAdd {
    pub shapes: Vec<CanvasShape>,
    pub layout: Option<CanvasLayout>,
    pub conversation_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasShapeUpdate {
    pub id: String,
    pub props: Object,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasShapesUpdate {
    pub shapes: Vec<CanvasShapeUpdate>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasShapesRemove {
    pub shape_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasViewport {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasArrange {
    pub layout: CanvasLayout,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasUserShapes {
    pub snapshot: JsString,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasSave {
    pub session_id: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CodeFileOpen {
    pub path: String,
    pub content: JsString,
    pub language: String,
    pub touched_status: Option<TouchedStatus>,
    pub conversation_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CodeFileUpdate {
    pub path: String,
    pub diff: JsString,
    pub original: JsString,
    pub modified: JsString,
    pub language: Option<String>,
    pub conversation_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CodeTerminalOutput {
    pub content: JsString,
    pub command: Option<JsString>,
    pub conversation_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CodeAnnotationAdd {
    pub path: String,
    pub line: f64,
    pub message: JsString,
    pub severity: Severity,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CodeAnnotationClear {
    pub path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CodeDiffHunk {
    pub path: String,
    pub hunk_index: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CodeRequestFile {
    pub path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorActivated {
    pub task_id: String,
    pub complexity: String,
    pub node_count: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorPlanDag {
    pub root_id: String,
    pub node_count: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorAssignment {
    pub provider: String,
    pub model: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorPlanReady {
    pub dag: SupervisorPlanDag,
    pub assignments: Vec<(String, SupervisorAssignment)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorWaveNode {
    pub node_id: String,
    pub provider: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorWaveStart {
    pub wave_index: f64,
    pub nodes: Vec<SupervisorWaveNode>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorNodeStart {
    pub node_id: String,
    pub provider: String,
    pub model: String,
    pub wave: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorNodeComplete {
    pub node_id: String,
    pub status: String,
    pub duration: f64,
    pub cost: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorNodeFailed {
    pub node_id: String,
    pub error: JsString,
    pub failure_level: f64,
    pub next_action: String,
    pub conversation_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorEscalation {
    pub node_id: String,
    pub from_provider: String,
    pub to_provider: String,
    pub reason: JsString,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorWaveResult {
    pub node_id: String,
    pub status: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorWaveDone {
    pub wave_index: f64,
    pub results: Vec<SupervisorWaveResult>,
    pub total_cost: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorVerifyStart {
    pub node_id: String,
    pub verifier_provider: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorVerifyDone {
    pub node_id: String,
    pub verdict: String,
    pub issues: Option<Vec<JsString>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorComplete {
    pub total_nodes: f64,
    pub succeeded: f64,
    pub failed: f64,
    /// Sent by the supervisor beside the declared members.
    pub blocked: Option<f64>,
    pub skipped: f64,
    pub cost: f64,
    pub duration: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SupervisorAborted {
    pub reason: JsString,
    pub completed_nodes: f64,
    pub partial_result: bool,
    pub conversation_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceModeSuggest {
    pub mode: String,
    pub reason: JsString,
    pub conversation_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceNotification {
    pub title: JsString,
    pub message: JsString,
    pub severity: Severity,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceBudgetWarning {
    pub source: String,
    pub pct: f64,
    pub used_usd: f64,
    pub limit_usd: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceBudgetExceeded {
    pub source: String,
    pub pct: f64,
    pub used_usd: f64,
    pub limit_usd: f64,
    pub is_global: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Substep {
    pub id: String,
    pub label: JsString,
    pub status: SubstepStatus,
    pub order: f64,
    pub files: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorSubstep {
    pub root_id: String,
    pub node_id: String,
    pub substep: Substep,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NarrativeMilestone {
    pub current: f64,
    pub total: f64,
    pub label: JsString,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProgressNarrative {
    pub node_id: Option<String>,
    pub conversation_id: Option<String>,
    pub narrative: JsString,
    pub lang: String,
    pub milestone: Option<NarrativeMilestone>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShapePosition {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentDrawShape {
    pub r#type: Option<String>,
    pub id: String,
    pub props: Object,
    pub position: Option<ShapePosition>,
    pub connections: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasAgentDraw {
    pub action: AgentDrawAction,
    pub shapes: Vec<AgentDrawShape>,
    pub layout: Option<CanvasLayout>,
    pub viewport: Option<CanvasViewport>,
    pub intent: Option<JsString>,
    pub auto_switch: Option<bool>,
    pub conversation_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FeedbackSnapshot {
    pub shape_count: f64,
    pub selected_types: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasUserFeedback {
    pub action: CanvasFeedbackAction,
    pub shape_ids: Vec<String>,
    pub annotation: Option<JsString>,
    pub snapshot: Option<FeedbackSnapshot>,
}

/// `WorkspaceEventMap`: an event of the workspace with its payload.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkspaceEvent {
    MonitorClear,
    MonitorDagInit(MonitorDag),
    MonitorTaskUpdate(MonitorTaskUpdate),
    MonitorReviewResult(MonitorReviewResult),
    MonitorAgentActivity(MonitorAgentActivity),
    MonitorGateRequest(MonitorGateRequest),
    MonitorDagRestructure(MonitorDag),
    MonitorGateResponse(MonitorGateResponse),
    MonitorRetryTask(MonitorTaskRef),
    MonitorResumeTask(MonitorTaskRef),
    MonitorCancelTask(MonitorTaskRef),
    MonitorMoveTask(MonitorMoveTask),
    CanvasShapesAdd(CanvasShapesAdd),
    CanvasShapesUpdate(CanvasShapesUpdate),
    CanvasShapesRemove(CanvasShapesRemove),
    CanvasViewport(CanvasViewport),
    CanvasArrange(CanvasArrange),
    CanvasUserShapes(CanvasUserShapes),
    CanvasSave(CanvasSave),
    CodeFileOpen(CodeFileOpen),
    CodeFileUpdate(CodeFileUpdate),
    CodeTerminalOutput(CodeTerminalOutput),
    CodeTerminalClear,
    CodeAnnotationAdd(CodeAnnotationAdd),
    CodeAnnotationClear(CodeAnnotationClear),
    CodeAcceptDiff(CodeDiffHunk),
    CodeRejectDiff(CodeDiffHunk),
    CodeRequestFile(CodeRequestFile),
    SupervisorActivated(SupervisorActivated),
    SupervisorPlanReady(SupervisorPlanReady),
    SupervisorWaveStart(SupervisorWaveStart),
    SupervisorNodeStart(SupervisorNodeStart),
    SupervisorNodeComplete(SupervisorNodeComplete),
    SupervisorNodeFailed(SupervisorNodeFailed),
    SupervisorEscalation(SupervisorEscalation),
    SupervisorWaveDone(SupervisorWaveDone),
    SupervisorVerifyStart(SupervisorVerifyStart),
    SupervisorVerifyDone(SupervisorVerifyDone),
    SupervisorComplete(SupervisorComplete),
    SupervisorAborted(SupervisorAborted),
    WorkspaceModeSuggest(WorkspaceModeSuggest),
    WorkspaceNotification(WorkspaceNotification),
    BudgetWarning(WorkspaceBudgetWarning),
    BudgetExceeded(WorkspaceBudgetExceeded),
    MonitorSubstep(MonitorSubstep),
    ProgressNarrative(ProgressNarrative),
    CanvasAgentDraw(CanvasAgentDraw),
    CanvasUserFeedback(CanvasUserFeedback),
}

impl Event for WorkspaceEvent {
    fn name(&self) -> &'static str {
        match self {
            Self::MonitorClear => "monitor:clear",
            Self::MonitorDagInit(_) => "monitor:dag_init",
            Self::MonitorTaskUpdate(_) => "monitor:task_update",
            Self::MonitorReviewResult(_) => "monitor:review_result",
            Self::MonitorAgentActivity(_) => "monitor:agent_activity",
            Self::MonitorGateRequest(_) => "monitor:gate_request",
            Self::MonitorDagRestructure(_) => "monitor:dag_restructure",
            Self::MonitorGateResponse(_) => "monitor:gate_response",
            Self::MonitorRetryTask(_) => "monitor:retry_task",
            Self::MonitorResumeTask(_) => "monitor:resume_task",
            Self::MonitorCancelTask(_) => "monitor:cancel_task",
            Self::MonitorMoveTask(_) => "monitor:move_task",
            Self::CanvasShapesAdd(_) => "canvas:shapes_add",
            Self::CanvasShapesUpdate(_) => "canvas:shapes_update",
            Self::CanvasShapesRemove(_) => "canvas:shapes_remove",
            Self::CanvasViewport(_) => "canvas:viewport",
            Self::CanvasArrange(_) => "canvas:arrange",
            Self::CanvasUserShapes(_) => "canvas:user_shapes",
            Self::CanvasSave(_) => "canvas:save",
            Self::CodeFileOpen(_) => "code:file_open",
            Self::CodeFileUpdate(_) => "code:file_update",
            Self::CodeTerminalOutput(_) => "code:terminal_output",
            Self::CodeTerminalClear => "code:terminal_clear",
            Self::CodeAnnotationAdd(_) => "code:annotation_add",
            Self::CodeAnnotationClear(_) => "code:annotation_clear",
            Self::CodeAcceptDiff(_) => "code:accept_diff",
            Self::CodeRejectDiff(_) => "code:reject_diff",
            Self::CodeRequestFile(_) => "code:request_file",
            Self::SupervisorActivated(_) => "supervisor:activated",
            Self::SupervisorPlanReady(_) => "supervisor:plan_ready",
            Self::SupervisorWaveStart(_) => "supervisor:wave_start",
            Self::SupervisorNodeStart(_) => "supervisor:node_start",
            Self::SupervisorNodeComplete(_) => "supervisor:node_complete",
            Self::SupervisorNodeFailed(_) => "supervisor:node_failed",
            Self::SupervisorEscalation(_) => "supervisor:escalation",
            Self::SupervisorWaveDone(_) => "supervisor:wave_done",
            Self::SupervisorVerifyStart(_) => "supervisor:verify_start",
            Self::SupervisorVerifyDone(_) => "supervisor:verify_done",
            Self::SupervisorComplete(_) => "supervisor:complete",
            Self::SupervisorAborted(_) => "supervisor:aborted",
            Self::WorkspaceModeSuggest(_) => "workspace:mode_suggest",
            Self::WorkspaceNotification(_) => "workspace:notification",
            Self::BudgetWarning(_) => "budget:warning",
            Self::BudgetExceeded(_) => "budget:exceeded",
            Self::MonitorSubstep(_) => "monitor:substep",
            Self::ProgressNarrative(_) => "progress:narrative",
            Self::CanvasAgentDraw(_) => "canvas:agent_draw",
            Self::CanvasUserFeedback(_) => "canvas:user_feedback",
        }
    }
}
