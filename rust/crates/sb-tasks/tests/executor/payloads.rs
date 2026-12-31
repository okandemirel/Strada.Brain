//! The bus events as the recorder writes them.

use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_js::json::{Object, Value};

use super::sort_keys;

/// An object of the fields that are there, keys sorted.
pub fn object(fields: Vec<(&str, Option<Value>)>) -> Value {
    let found: Object = fields
        .into_iter()
        .filter_map(|(k, v)| v.map(|v| (k, v)))
        .collect();
    sort_keys(&Value::Object(found))
}

pub fn some(value: impl Into<Value>) -> Option<Value> {
    Some(value.into())
}

pub fn text_of(value: &Option<String>) -> Option<Value> {
    value.as_deref().map(Into::into)
}

pub fn workspace_payload(event: &WorkspaceEvent) -> Value {
    match event {
        WorkspaceEvent::ProgressNarrative(p) => object(vec![
            ("nodeId", text_of(&p.node_id)),
            ("conversationId", text_of(&p.conversation_id)),
            ("narrative", some(p.narrative.clone())),
            ("lang", some(p.lang.as_str())),
            (
                "milestone",
                p.milestone.as_ref().map(|m| {
                    object(vec![
                        ("current", some(m.current)),
                        ("total", some(m.total)),
                        ("label", some(m.label.clone())),
                    ])
                }),
            ),
        ]),
        WorkspaceEvent::CanvasAgentDraw(d) => {
            let shapes: Vec<Value> = d
                .shapes
                .iter()
                .map(|s| {
                    object(vec![
                        ("type", text_of(&s.r#type)),
                        ("id", some(s.id.as_str())),
                        ("props", some(Value::Object(s.props.clone()))),
                        (
                            "position",
                            s.position
                                .as_ref()
                                .map(|p| object(vec![("x", some(p.x)), ("y", some(p.y))])),
                        ),
                    ])
                })
                .collect();
            object(vec![
                ("action", some(d.action.as_str())),
                ("shapes", some(shapes)),
                ("layout", d.layout.map(|l| l.as_str().into())),
                ("intent", d.intent.clone().map(Into::into)),
                ("autoSwitch", d.auto_switch.map(Into::into)),
                ("conversationId", text_of(&d.conversation_id)),
            ])
        }
        WorkspaceEvent::MonitorDagInit(dag) => {
            let nodes: Vec<Value> = dag
                .nodes
                .iter()
                .map(|n| {
                    let depends: Vec<Value> =
                        n.depends_on.iter().map(|d| d.as_str().into()).collect();
                    object(vec![
                        ("id", some(n.id.as_str())),
                        ("task", some(n.task.clone())),
                        ("status", some(n.status.as_str())),
                        ("reviewStatus", some(n.review_status.as_str())),
                        ("depth", some(n.depth)),
                        ("dependsOn", some(depends)),
                    ])
                })
                .collect();
            let edges: Vec<Value> = dag
                .edges
                .iter()
                .map(|e| {
                    object(vec![
                        ("source", some(e.source.as_str())),
                        ("target", some(e.target.as_str())),
                    ])
                })
                .collect();
            object(vec![
                ("rootId", some(dag.root_id.as_str())),
                ("nodes", some(nodes)),
                ("edges", some(edges)),
                ("conversationId", text_of(&dag.conversation_id)),
            ])
        }
        _ => Value::Null,
    }
}

pub fn daemon_payload(event: &DaemonEvent) -> Value {
    match event {
        DaemonEvent::GoalStarted(e) => object(vec![
            ("rootId", some(e.root_id.as_str())),
            ("taskDescription", some(e.task_description.clone())),
            ("conversationId", text_of(&e.conversation_id)),
            ("nodeCount", some(e.node_count)),
            ("estimatedMinutes", e.estimated_minutes.map(Into::into)),
            ("timestamp", some(e.timestamp)),
        ]),
        DaemonEvent::GoalComplete(e) => object(vec![
            ("chatId", text_of(&e.chat_id)),
            ("channelType", text_of(&e.channel_type)),
            ("rootId", some(e.root_id.as_str())),
            ("taskDescription", some(e.task_description.clone())),
            ("durationMs", some(e.duration_ms)),
            ("successCount", some(e.success_count)),
            ("failureCount", some(e.failure_count)),
            ("timestamp", some(e.timestamp)),
        ]),
        DaemonEvent::GoalFailed(e) => object(vec![
            ("chatId", text_of(&e.chat_id)),
            ("channelType", text_of(&e.channel_type)),
            ("rootId", some(e.root_id.as_str())),
            ("error", some(e.error.clone())),
            ("failureCount", some(e.failure_count)),
            ("timestamp", some(e.timestamp)),
        ]),
        _ => Value::Null,
    }
}
