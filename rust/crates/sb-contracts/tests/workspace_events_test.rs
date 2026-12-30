//! `tests/unit/workspace-events.test.ts`: the shapes the event map takes.

use sb_contracts::dashboard::workspace_events::*;
use sb_js::json::Object;

fn update(status: &str) -> MonitorTaskUpdate {
    MonitorTaskUpdate {
        root_id: "r1".into(),
        node_id: "n1".into(),
        status: status.into(),
        error: None,
        review_status: None,
        agent_id: None,
        phase: None,
        progress: None,
        elapsed: None,
        started_at: None,
        completed_at: None,
        output: None,
        conversation_id: None,
    }
}

#[test]
fn monitor_task_update_accepts_optional_phase_progress_elapsed() {
    let event = MonitorTaskUpdate {
        phase: Some(MonitorPhase::Acting),
        progress: Some(TaskProgress {
            current: 3.0,
            total: 7.0,
            unit: "files".into(),
        }),
        elapsed: Some(12000.0),
        ..update("executing")
    };
    assert_eq!(event.phase.map(MonitorPhase::as_str), Some("acting"));
    assert_eq!(event.progress.map(|p| p.current), Some(3.0));
    assert_eq!(event.elapsed, Some(12000.0));
}

#[test]
fn monitor_task_update_works_without_new_fields() {
    assert_eq!(update("completed").phase, None);
}

#[test]
fn monitor_substep_has_required_fields() {
    let event = MonitorSubstep {
        root_id: "r1".into(),
        node_id: "n1".into(),
        substep: Substep {
            id: "s1".into(),
            label: "Analyzing auth.ts".into(),
            status: SubstepStatus::Active,
            order: 1.0,
            files: Some(vec!["auth.ts".into()]),
        },
    };
    assert_eq!(event.substep.status.as_str(), "active");
}

#[test]
fn progress_narrative_has_required_fields() {
    let event = ProgressNarrative {
        node_id: None,
        conversation_id: None,
        narrative: "Fixing auth middleware".into(),
        lang: "en".into(),
        milestone: Some(NarrativeMilestone {
            current: 2.0,
            total: 5.0,
            label: "2/5 tasks".into(),
        }),
    };
    assert_eq!(event.milestone.map(|m| m.current), Some(2.0));
}

#[test]
fn canvas_agent_draw_has_required_fields() {
    let mut props = Object::new();
    props.insert("title", "Fix bug");
    let event = CanvasAgentDraw {
        action: AgentDrawAction::Draw,
        shapes: vec![AgentDrawShape {
            r#type: Some("task-card".into()),
            id: "tc1".into(),
            props,
            position: None,
            connections: None,
        }],
        layout: Some(CanvasLayout::Tree),
        viewport: None,
        intent: Some("Plan visualization".into()),
        auto_switch: None,
        conversation_id: None,
    };
    assert_eq!(event.action.as_str(), "draw");
    assert_eq!(event.shapes.len(), 1);
}

#[test]
fn canvas_user_feedback_has_required_fields() {
    let event = CanvasUserFeedback {
        action: CanvasFeedbackAction::Select,
        shape_ids: vec!["s1".into(), "s2".into()],
        annotation: Some("Focus on this".into()),
        snapshot: None,
    };
    assert_eq!(event.shape_ids.len(), 2);
}
