//! The members of the workspace events in the order each emitter of the original writes them,
//! and the texts a failing identity store and an odd gate body leave.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web2_ws_support;

use std::rc::Rc;

use common::web::http;
use sb_contracts::AppError;
use sb_contracts::dashboard::workspace_events::*;
use sb_js::json::{Object, stringify};
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};
use sb_web::dashboard::monitor_read_scope::{MonitorReadScope, monitor_read_scope};
use sb_web::dashboard::monitor_routes::{MonitorActivityLog, handle_monitor_route};
use sb_web::dashboard::workspace_event_json::payload_value;
use w10_web2_ws_support::{logger, record, route, under, workspace_bus};

fn written(event: WorkspaceEvent) -> String {
    stringify(&payload_value(&event)).unwrap()
}

fn update() -> MonitorTaskUpdate {
    MonitorTaskUpdate {
        root_id: "r".into(),
        node_id: "n".into(),
        status: "failed".into(),
        output: None,
        error: None,
        review_status: None,
        agent_id: None,
        phase: None,
        progress: None,
        elapsed: None,
        started_at: None,
        completed_at: None,
        conversation_id: Some("c".into()),
    }
}

/// `SupervisorDispatcher`'s literal: agent, phase, clock, elapsed, then output and error.
#[test]
fn a_dispatchers_task_update_keeps_its_member_order() {
    let event = MonitorTaskUpdate {
        agent_id: Some("a".into()),
        phase: Some(MonitorPhase::Acting),
        completed_at: Some(9.0),
        elapsed: Some(4.0),
        output: Some("out".into()),
        error: Some("err".into()),
        ..update()
    };
    assert_eq!(
        written(WorkspaceEvent::MonitorTaskUpdate(event)),
        r#"{"rootId":"r","nodeId":"n","status":"failed","agentId":"a","phase":"acting","completedAt":9,"elapsed":4,"output":"out","error":"err","conversationId":"c"}"#
    );
}

fn narrative(milestone: Option<NarrativeMilestone>) -> String {
    written(WorkspaceEvent::ProgressNarrative(ProgressNarrative {
        node_id: Some("n".into()),
        conversation_id: Some("c".into()),
        narrative: "text".into(),
        lang: "en".into(),
        milestone,
    }))
}

/// The background executor names the conversation before the text, the supervisor after it.
#[test]
fn a_narrative_keeps_the_member_order_of_its_emitter() {
    let milestone = NarrativeMilestone {
        current: 1.0,
        total: 2.0,
        label: "l".into(),
    };
    assert_eq!(
        narrative(Some(milestone)),
        r#"{"nodeId":"n","conversationId":"c","narrative":"text","lang":"en","milestone":{"current":1,"total":2,"label":"l"}}"#
    );
    assert_eq!(
        narrative(None),
        r#"{"nodeId":"n","narrative":"text","lang":"en","conversationId":"c"}"#
    );
}

fn draw(intent: &str, position: Option<ShapePosition>) -> String {
    written(WorkspaceEvent::CanvasAgentDraw(CanvasAgentDraw {
        action: AgentDrawAction::Draw,
        shapes: vec![AgentDrawShape {
            r#type: Some("task-card".into()),
            id: "s".into(),
            props: Object::new(),
            position,
            connections: None,
        }],
        layout: Some(CanvasLayout::Flow),
        viewport: None,
        intent: Some(intent.into()),
        auto_switch: Some(false),
        conversation_id: Some("c".into()),
    }))
}

/// The goal board and the supervisor's canvas write their members in different orders.
#[test]
fn a_canvas_draw_keeps_the_member_order_of_its_emitter() {
    assert_eq!(
        draw(
            "goal_execution_board",
            Some(ShapePosition { x: 1.0, y: 2.0 })
        ),
        r#"{"action":"draw","intent":"goal_execution_board","autoSwitch":false,"layout":"flow","conversationId":"c","shapes":[{"id":"s","type":"task-card","position":{"x":1,"y":2},"props":{}}]}"#
    );
    assert_eq!(
        draw("supervisor:plan", None),
        r#"{"action":"draw","layout":"flow","intent":"supervisor:plan","autoSwitch":false,"shapes":[{"type":"task-card","id":"s","props":{}}],"conversationId":"c"}"#
    );
}

struct Locked;

impl Locked {
    fn error() -> AppError {
        let mut error = AppError::new("database is locked");
        error.name = "SqliteError".into();
        error
    }
}

impl InstanceIdentityStoreView for Locked {
    fn verify(&self, _: &str, _: &str) -> Result<bool, AppError> {
        Err(Self::error())
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        Err(Self::error())
    }
    fn has(&self, _: &str) -> Result<bool, AppError> {
        Err(Self::error())
    }
    fn count(&self) -> Result<f64, AppError> {
        Err(Self::error())
    }
}

/// `String(error)` names the error's own class, not always `Error`.
#[test]
fn an_unreadable_identity_store_is_named_as_the_error_names_itself() {
    set_instance_identity_store(Some(Rc::new(Locked)));
    let scope = monitor_read_scope(None);
    set_instance_identity_store(None);
    let MonitorReadScope::Unavailable { why } = scope else {
        panic!("the store cannot be read");
    };
    assert_eq!(
        why,
        "the identity database could not be read: SqliteError: database is locked"
    );
}

/// The body's `rootId` reaches the event as it was sent, whatever its type.
#[test]
fn a_gate_decision_carries_the_root_id_as_sent() {
    logger();
    sb_rt::run(async {
        let bus = workspace_bus();
        let seen = record(&bus, &["monitor:gate_response"]);
        let activity = MonitorActivityLog::default();
        let server = route(move |exchange| {
            let (url, method) = (exchange.req.url.clone(), exchange.req.method.clone());
            handle_monitor_route(&url, &method, exchange, None, None, Some(&bus), &activity)
                .unwrap()
        });
        let sent = [
            r#"{"rootId":5}"#,
            r#"{"rootId":{"a":1}}"#,
            r#"{"rootId":false}"#,
            r#"{"rootId":"\ud83d"}"#,
            r#"{"rootId":null}"#,
        ];
        for body in sent {
            let url = "/api/monitor/task/x/skip";
            let reply = http(server.port(), "POST", url, &[], body.as_bytes()).await;
            assert_eq!(reply.status, 200);
        }
        let roots: Vec<String> = under(&seen, "monitor:gate_response")
            .iter()
            .map(|event| stringify(event.get("rootId").unwrap()).unwrap())
            .collect();
        assert_eq!(roots, ["5", r#"{"a":1}"#, "false", r#""\ud83d""#, r#""""#]);
        server.close();
    })
    .unwrap();
}
