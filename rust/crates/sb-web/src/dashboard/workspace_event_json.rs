//! A workspace event's payload as `JSON.stringify` writes it: the members in the order the
//! emitter's object literal holds them, absent ones left out.

use sb_contracts::dashboard::workspace_events::{
    AgentDrawShape, CanvasViewport, DagEdge, DagNodeShape, MonitorDag, MonitorTaskRef,
    WorkspaceEvent,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};

/// An object literal being built: an absent member is not written.
#[derive(Default)]
struct Literal(Object);

impl Literal {
    fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.0.insert(key, value);
        self
    }

    fn opt(mut self, key: &str, value: Option<impl Into<Value>>) -> Self {
        if let Some(value) = value {
            self.0.insert(key, value);
        }
        self
    }

    fn done(self) -> Value {
        Value::Object(self.0)
    }
}

fn literal() -> Literal {
    Literal::default()
}

fn list<T>(items: &[T], each: impl Fn(&T) -> Value) -> Value {
    Value::Array(items.iter().map(each).collect())
}

fn text(value: &str) -> Value {
    Value::from(value)
}

fn strings(items: &[String]) -> Value {
    list(items, |s| text(s))
}

fn js(value: &JsString) -> Value {
    Value::from(value.clone())
}

fn owned(value: &Option<String>) -> Option<Value> {
    value.as_deref().map(text)
}

fn number(n: f64) -> Value {
    Value::Number(n)
}

fn node(node: &DagNodeShape) -> Value {
    literal()
        .with("id", text(&node.id))
        .with("task", js(&node.task))
        .with("status", text(&node.status))
        .with("reviewStatus", text(&node.review_status))
        .with("depth", number(node.depth))
        .with("dependsOn", strings(&node.depends_on))
        .done()
}

fn edge(edge: &DagEdge) -> Value {
    literal()
        .with("source", text(&edge.source))
        .with("target", text(&edge.target))
        .done()
}

fn dag(dag: &MonitorDag) -> Value {
    literal()
        .with("rootId", text(&dag.root_id))
        .with("nodes", list(&dag.nodes, node))
        .with("edges", list(&dag.edges, edge))
        .opt("conversationId", owned(&dag.conversation_id))
        .done()
}

fn task_ref(task: &MonitorTaskRef) -> Value {
    literal()
        .opt("rootId", owned(&task.root_id))
        .opt("nodeId", owned(&task.node_id))
        .opt("taskId", owned(&task.task_id))
        .done()
}

fn viewport(v: &CanvasViewport) -> Value {
    literal()
        .with("x", number(v.x))
        .with("y", number(v.y))
        .with("zoom", number(v.zoom))
        .done()
}

/// The supervisor's order: `type, id, props`.
fn supervisor_shape(shape: &AgentDrawShape) -> Value {
    literal()
        .opt("type", owned(&shape.r#type))
        .with("id", text(&shape.id))
        .with("props", Value::Object(shape.props.clone()))
        .done()
}

/// The goal board's order: `id, type, position, props`.
fn draw_shape(shape: &AgentDrawShape) -> Value {
    literal()
        .with("id", text(&shape.id))
        .opt("type", owned(&shape.r#type))
        .opt(
            "position",
            shape.position.as_ref().map(|p| {
                literal()
                    .with("x", number(p.x))
                    .with("y", number(p.y))
                    .done()
            }),
        )
        .with("props", Value::Object(shape.props.clone()))
        .opt("connections", shape.connections.as_deref().map(strings))
        .done()
}

/// The payload of `event`, as the frame holds it.
pub fn payload_value(event: &WorkspaceEvent) -> Value {
    use WorkspaceEvent as E;
    match event {
        E::MonitorClear | E::CodeTerminalClear => literal().done(),
        E::MonitorDagInit(p) | E::MonitorDagRestructure(p) => dag(p),
        E::MonitorTaskUpdate(p) => literal()
            .with("rootId", text(&p.root_id))
            .with("nodeId", text(&p.node_id))
            .with("status", text(&p.status))
            .opt("reviewStatus", owned(&p.review_status))
            .opt("agentId", owned(&p.agent_id))
            .opt("phase", p.phase.map(|phase| text(phase.as_str())))
            .opt(
                "progress",
                p.progress.as_ref().map(|progress| {
                    literal()
                        .with("current", number(progress.current))
                        .with("total", number(progress.total))
                        .with("unit", text(&progress.unit))
                        .done()
                }),
            )
            .opt("startedAt", p.started_at.map(number))
            .opt("completedAt", p.completed_at.map(number))
            .opt("elapsed", p.elapsed.map(number))
            .opt("output", p.output.as_ref().map(js))
            .opt("error", p.error.as_ref().map(js))
            .opt("conversationId", owned(&p.conversation_id))
            .done(),
        E::MonitorReviewResult(p) => literal()
            .with("rootId", text(&p.root_id))
            .with("nodeId", text(&p.node_id))
            .with("reviewType", text(p.review_type.as_str()))
            .with("passed", p.passed)
            .with(
                "issues",
                list(&p.issues, |issue| {
                    literal()
                        .opt("file", owned(&issue.file))
                        .opt("line", issue.line.map(number))
                        .with("message", js(&issue.message))
                        .opt("severity", owned(&issue.severity))
                        .done()
                }),
            )
            .with("iteration", number(p.iteration))
            .with("maxIterations", number(p.max_iterations))
            .done(),
        E::MonitorAgentActivity(p) => literal()
            .opt("taskId", owned(&p.task_id))
            .with("action", text(&p.action))
            .opt("tool", owned(&p.tool))
            .with("detail", js(&p.detail))
            .with("timestamp", number(p.timestamp))
            .opt("conversationId", owned(&p.conversation_id))
            .done(),
        E::MonitorGateRequest(p) => literal()
            .with("rootId", text(&p.root_id))
            .with("nodeId", text(&p.node_id))
            .with("gateType", text(p.gate_type.as_str()))
            .with("message", js(&p.message))
            .done(),
        E::MonitorGateResponse(p) => literal()
            .with("nodeId", text(&p.node_id))
            .with(
                "rootId",
                p.root_id_sent.clone().unwrap_or_else(|| text(&p.root_id)),
            )
            .with("action", text(p.action.as_str()))
            .with("source", text(&p.source))
            .with("timestamp", number(p.timestamp))
            .done(),
        E::MonitorRetryTask(p) | E::MonitorResumeTask(p) | E::MonitorCancelTask(p) => task_ref(p),
        E::MonitorMoveTask(p) => literal()
            .opt("rootId", owned(&p.root_id))
            .opt("taskId", owned(&p.task_id))
            .opt("nodeId", owned(&p.node_id))
            .opt("fromColumn", owned(&p.from_column))
            .opt("toColumn", owned(&p.to_column))
            .opt("newStatus", owned(&p.new_status))
            .opt("newReviewStatus", owned(&p.new_review_status))
            .opt("reviewStatus", owned(&p.review_status))
            .done(),
        E::CanvasShapesAdd(p) => literal()
            .with(
                "shapes",
                list(&p.shapes, |shape| {
                    literal()
                        .with("type", text(&shape.r#type))
                        .with("id", text(&shape.id))
                        .with("props", Value::Object(shape.props.clone()))
                        .done()
                }),
            )
            .opt("layout", p.layout.map(|layout| text(layout.as_str())))
            .opt("conversationId", owned(&p.conversation_id))
            .done(),
        E::CanvasShapesUpdate(p) => literal()
            .with(
                "shapes",
                list(&p.shapes, |shape| {
                    literal()
                        .with("id", text(&shape.id))
                        .with("props", Value::Object(shape.props.clone()))
                        .done()
                }),
            )
            .done(),
        E::CanvasShapesRemove(p) => literal().with("shapeIds", strings(&p.shape_ids)).done(),
        E::CanvasViewport(p) => viewport(p),
        E::CanvasArrange(p) => literal().with("layout", text(p.layout.as_str())).done(),
        E::CanvasUserShapes(p) => literal().with("snapshot", js(&p.snapshot)).done(),
        E::CanvasSave(p) => literal().with("sessionId", text(&p.session_id)).done(),
        E::CodeFileOpen(p) => literal()
            .with("path", text(&p.path))
            .with("content", js(&p.content))
            .with("language", text(&p.language))
            .opt(
                "touchedStatus",
                p.touched_status.map(|status| text(status.as_str())),
            )
            .opt("conversationId", owned(&p.conversation_id))
            .done(),
        E::CodeFileUpdate(p) => literal()
            .with("path", text(&p.path))
            .with("diff", js(&p.diff))
            .with("original", js(&p.original))
            .with("modified", js(&p.modified))
            .opt("language", owned(&p.language))
            .opt("conversationId", owned(&p.conversation_id))
            .done(),
        E::CodeTerminalOutput(p) => literal()
            .with("content", js(&p.content))
            .opt("command", p.command.as_ref().map(js))
            .opt("conversationId", owned(&p.conversation_id))
            .done(),
        E::CodeAnnotationAdd(p) => literal()
            .with("path", text(&p.path))
            .with("line", number(p.line))
            .with("message", js(&p.message))
            .with("severity", text(p.severity.as_str()))
            .done(),
        E::CodeAnnotationClear(p) => literal().with("path", text(&p.path)).done(),
        E::CodeAcceptDiff(p) | E::CodeRejectDiff(p) => literal()
            .with("path", text(&p.path))
            .with("hunkIndex", number(p.hunk_index))
            .done(),
        E::CodeRequestFile(p) => literal().with("path", text(&p.path)).done(),
        E::SupervisorActivated(p) => literal()
            .with("taskId", text(&p.task_id))
            .with("complexity", text(&p.complexity))
            .with("nodeCount", number(p.node_count))
            .done(),
        E::SupervisorPlanReady(p) => {
            let mut assignments = Object::new();
            for (node_id, assignment) in &p.assignments {
                assignments.insert(
                    node_id.as_str(),
                    literal()
                        .with("provider", text(&assignment.provider))
                        .with("model", text(&assignment.model))
                        .done(),
                );
            }
            literal()
                .with(
                    "dag",
                    literal()
                        .with("rootId", text(&p.dag.root_id))
                        .with("nodeCount", number(p.dag.node_count))
                        .done(),
                )
                .with("assignments", Value::Object(assignments))
                .done()
        }
        E::SupervisorWaveStart(p) => literal()
            .with("waveIndex", number(p.wave_index))
            .with(
                "nodes",
                list(&p.nodes, |n| {
                    literal()
                        .with("nodeId", text(&n.node_id))
                        .with("provider", text(&n.provider))
                        .done()
                }),
            )
            .done(),
        E::SupervisorNodeStart(p) => literal()
            .with("nodeId", text(&p.node_id))
            .with("provider", text(&p.provider))
            .with("model", text(&p.model))
            .with("wave", number(p.wave))
            .done(),
        E::SupervisorNodeComplete(p) => literal()
            .with("nodeId", text(&p.node_id))
            .with("status", text(&p.status))
            .with("duration", number(p.duration))
            .with("cost", number(p.cost))
            .done(),
        E::SupervisorNodeFailed(p) => literal()
            .with("nodeId", text(&p.node_id))
            .with("error", js(&p.error))
            .with("failureLevel", number(p.failure_level))
            .with("nextAction", text(&p.next_action))
            .opt("conversationId", owned(&p.conversation_id))
            .done(),
        E::SupervisorEscalation(p) => literal()
            .with("nodeId", text(&p.node_id))
            .with("fromProvider", text(&p.from_provider))
            .with("toProvider", text(&p.to_provider))
            .with("reason", js(&p.reason))
            .done(),
        E::SupervisorWaveDone(p) => literal()
            .with("waveIndex", number(p.wave_index))
            .with(
                "results",
                list(&p.results, |r| {
                    literal()
                        .with("nodeId", text(&r.node_id))
                        .with("status", text(&r.status))
                        .done()
                }),
            )
            .with("totalCost", number(p.total_cost))
            .done(),
        E::SupervisorVerifyStart(p) => literal()
            .with("nodeId", text(&p.node_id))
            .with("verifierProvider", text(&p.verifier_provider))
            .done(),
        E::SupervisorVerifyDone(p) => literal()
            .with("nodeId", text(&p.node_id))
            .with("verdict", text(&p.verdict))
            .opt("issues", p.issues.as_deref().map(|issues| list(issues, js)))
            .done(),
        E::SupervisorComplete(p) => literal()
            .with("totalNodes", number(p.total_nodes))
            .with("succeeded", number(p.succeeded))
            .with("failed", number(p.failed))
            .opt("blocked", p.blocked.map(number))
            .with("skipped", number(p.skipped))
            .with("cost", number(p.cost))
            .with("duration", number(p.duration))
            .done(),
        E::SupervisorAborted(p) => literal()
            .with("reason", js(&p.reason))
            .with("completedNodes", number(p.completed_nodes))
            .with("partialResult", p.partial_result)
            .opt("conversationId", owned(&p.conversation_id))
            .done(),
        E::WorkspaceModeSuggest(p) => literal()
            .with("mode", text(&p.mode))
            .with("reason", js(&p.reason))
            .opt("conversationId", owned(&p.conversation_id))
            .done(),
        E::WorkspaceNotification(p) => literal()
            .with("title", js(&p.title))
            .with("message", js(&p.message))
            .with("severity", text(p.severity.as_str()))
            .done(),
        E::BudgetWarning(p) => literal()
            .with("source", text(&p.source))
            .with("pct", number(p.pct))
            .with("usedUsd", number(p.used_usd))
            .with("limitUsd", number(p.limit_usd))
            .done(),
        E::BudgetExceeded(p) => literal()
            .with("source", text(&p.source))
            .with("pct", number(p.pct))
            .with("usedUsd", number(p.used_usd))
            .with("limitUsd", number(p.limit_usd))
            .with("isGlobal", p.is_global)
            .done(),
        E::MonitorSubstep(p) => literal()
            .with("rootId", text(&p.root_id))
            .with("nodeId", text(&p.node_id))
            .with(
                "substep",
                literal()
                    .with("id", text(&p.substep.id))
                    .with("label", js(&p.substep.label))
                    .with("status", text(p.substep.status.as_str()))
                    .with("order", number(p.substep.order))
                    .opt("files", p.substep.files.as_deref().map(strings))
                    .done(),
            )
            .done(),
        E::ProgressNarrative(p) => {
            // The background executor, which alone sends a milestone, names the conversation
            // before the text; the supervisor names it last.
            let (first, last) = match p.milestone {
                Some(_) => (owned(&p.conversation_id), None),
                None => (None, owned(&p.conversation_id)),
            };
            literal()
                .opt("nodeId", owned(&p.node_id))
                .opt("conversationId", first)
                .with("narrative", js(&p.narrative))
                .with("lang", text(&p.lang))
                .opt(
                    "milestone",
                    p.milestone.as_ref().map(|m| {
                        literal()
                            .with("current", number(m.current))
                            .with("total", number(m.total))
                            .with("label", js(&m.label))
                            .done()
                    }),
                )
                .opt("conversationId", last)
                .done()
        }
        E::CanvasAgentDraw(p) => {
            // The supervisor's canvas and the goal board each have an order of their own.
            let supervisor = p
                .intent
                .as_ref()
                .is_some_and(|intent| intent.to_string_lossy().starts_with("supervisor:"));
            let layout = p.layout.map(|layout| text(layout.as_str()));
            let conversation = owned(&p.conversation_id);
            let start = literal().with("action", text(p.action.as_str()));
            let intent = p.intent.as_ref().map(js);
            if supervisor {
                start
                    .opt("layout", layout)
                    .opt("intent", intent)
                    .opt("autoSwitch", p.auto_switch)
                    .opt("viewport", p.viewport.as_ref().map(viewport))
                    .with("shapes", list(&p.shapes, supervisor_shape))
                    .opt("conversationId", conversation)
                    .done()
            } else {
                start
                    .opt("intent", intent)
                    .opt("autoSwitch", p.auto_switch)
                    .opt("layout", layout)
                    .opt("viewport", p.viewport.as_ref().map(viewport))
                    .opt("conversationId", conversation)
                    .with("shapes", list(&p.shapes, draw_shape))
                    .done()
            }
        }
        E::CanvasUserFeedback(p) => literal()
            .with("action", text(p.action.as_str()))
            .with("shapeIds", strings(&p.shape_ids))
            .opt("annotation", p.annotation.as_ref().map(js))
            .opt(
                "snapshot",
                p.snapshot.as_ref().map(|s| {
                    literal()
                        .with("shapeCount", number(s.shape_count))
                        .with("selectedTypes", strings(&s.selected_types))
                        .done()
                }),
            )
            .done(),
    }
}
