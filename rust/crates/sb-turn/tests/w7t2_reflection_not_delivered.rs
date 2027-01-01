//! `src/agents/reflection-not-delivered.test.ts`.
//!
//! The original answers `unmetDeliveryConditions` with a fixed line; here a real guard measures a
//! run whose 36 captured frames are identical, which says the same line. Its task type
//! `code_generation` names no type the gates know; here it is `Planning`, which no work gate asks
//! about either. `criticality: "normal"` is `Medium`.

#![allow(clippy::unwrap_used)]

mod w7t2_reflection_common;

use std::rc::Rc;

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskType};
use sb_js::json::{Object, Value};
use sb_turn::agents::orchestrator_reflection_handler::*;
use sb_turn::agents::orchestrator_supervisor_routing::SupervisorRole;
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};
use w7t2_reflection_common::*;

const DRAFT: &str = "Implemented the irrigation module and its tests.";
const NOT_DRAWN: &str =
    "the game has never been observed to render: all 36 captured frames are identical";

fn track(guard: &StradaConformanceGuard, tool: &str, input: (&str, Value)) {
    let input: Object = [input].into_iter().collect();
    guard
        .track_tool_call(tool, &input, false, &js(""), None)
        .unwrap();
}

/// A run that changed a picture, played the game and captured the same frame 36 times. The
/// guard's asks are spent, as `getPrompt` answers nothing in the original.
fn never_drawn(root: &std::path::Path) -> Rc<StradaConformanceGuard> {
    // The temporary directory is behind a link on macOS.
    let root = &sb_log::node_fs::canonicalize(root).unwrap();
    let guard = StradaConformanceGuard::new(
        Some(StradaDepsStatus {
            core_installed: true,
            core_path: Some("/core".into()),
            modules_installed: true,
            modules_path: Some("/modules".into()),
            mcp_installed: true,
            mcp_path: Some("/mcp".to_owned()),
            mcp_version: Value::from("1.0.0"),
            ..StradaDepsStatus::default()
        }),
        ConformanceGuardOptions {
            enabled: Some(true),
            project_path: Some(root.to_string_lossy().into_owned()),
            ..ConformanceGuardOptions::default()
        },
    );
    let picture = root.join("Assets/Art/glaze.png");
    std::fs::create_dir_all(picture.parent().unwrap()).unwrap();
    std::fs::write(&picture, "glaze").unwrap();
    std::fs::create_dir_all(root.join("Recordings")).unwrap();
    for frame in 0..36 {
        std::fs::write(
            root.join(format!("Recordings/frame_{frame:05}.png")),
            "same",
        )
        .unwrap();
    }
    let picture = picture.to_string_lossy().into_owned();
    track(
        &guard,
        "file_write",
        ("path", Value::from(picture.as_str())),
    );
    track(
        &guard,
        "unity_playmode_verify",
        ("captureFrames", Value::Number(60.0)),
    );
    for _ in 0..40 {
        if guard.get_prompt().unwrap().is_none() {
            break;
        }
        track(&guard, "file_read", ("path", Value::from("a")));
    }
    assert_eq!(guard.get_prompt().unwrap(), None);
    assert_eq!(guard.unmet_delivery_conditions().unwrap(), [NOT_DRAWN]);
    Rc::new(guard)
}

fn core_that_approves(guard: Option<Rc<StradaConformanceGuard>>, seen: &Rc<Seen>) -> HandlerCore {
    let mut out = core(
        "build the game",
        Some(DRAFT),
        strategy(TaskType::Planning, TaskComplexity::Moderate, "p", "m"),
        assignment(SupervisorRole::Executor, "p", "m"),
        Rc::new(Deps::default()),
        seen,
    );
    if let Some(guard) = guard {
        out.strada_conformance = guard;
    }
    out.chat_id = "c".to_owned();
    out.identity_key = "u".to_owned();
    out
}

/// Runs the background handler; `outstanding` is whether the delivery condition is unmet.
async fn bg_done(outstanding: bool) -> (LoopAction, Rc<Seen>) {
    let root = tempfile::tempdir().unwrap();
    let guard = outstanding.then(|| never_drawn(root.path()));
    let seen = Rc::new(Seen::default());
    let ctx = BgReflectionContext {
        core: core_that_approves(guard, &seen),
        bg: BgHandlerContext {
            system_prompt: js("s"),
            ..bg("T", 0.0, None, &seen)
        },
    };
    let result = handle_bg_reflection_done(reflecting("build the game"), ctx)
        .await
        .unwrap();
    (result, seen)
}

async fn ix_done(outstanding: bool) -> (LoopAction, Rc<Seen>) {
    let root = tempfile::tempdir().unwrap();
    let guard = outstanding.then(|| never_drawn(root.path()));
    let seen = Rc::new(Seen::default());
    let ctx = InteractiveReflectionContext {
        core: core_that_approves(guard, &seen),
        interactive: InteractiveHandlerContext {
            system_prompt: js("s"),
            ..interactive(None)
        },
    };
    let result = handle_interactive_reflection_done(reflecting("build the game"), ctx)
        .await
        .unwrap();
    (result, seen)
}

fn done(action: LoopAction) -> (String, Option<ActionStatus>) {
    match action {
        LoopAction::Done {
            visible_text,
            status,
            ..
        } => (visible_text.to_string_lossy(), status),
        other => panic!("expected done, got {other:?}"),
    }
}

fn blocked_with_the_reason(seen: &Seen) -> bool {
    seen.outcomes
        .borrow()
        .iter()
        .any(|o| o.status.as_str() == "blocked" && o.reason.as_ref() == Some(&js(NOT_DRAWN)))
}

#[test]
fn bg_does_not_report_completion() {
    run(async {
        let (result, _) = bg_done(true).await;
        assert_eq!(done(result).1, Some(ActionStatus::Blocked));
    });
}

#[test]
fn bg_names_the_condition_keeping_the_work_reported() {
    run(async {
        let (result, _) = bg_done(true).await;
        let (text, _) = done(result);
        assert!(text.contains("NOT DELIVERED"), "{text}");
        assert!(
            text.contains("all 36 captured frames are identical"),
            "{text}"
        );
        assert!(text.contains("Implemented the irrigation module"), "{text}");
    });
}

#[test]
fn bg_records_the_phase_as_blocked_with_the_reason_not_approved() {
    run(async {
        let (_, seen) = bg_done(true).await;
        assert!(blocked_with_the_reason(&seen));
        assert!(!seen.statuses().contains(&"approved"));
    });
}

#[test]
fn bg_completes_as_before_when_nothing_is_outstanding() {
    run(async {
        let (result, seen) = bg_done(false).await;
        let (text, status) = done(result);
        assert_eq!(status, None);
        assert!(!text.contains("NOT DELIVERED"), "{text}");
        assert!(seen.statuses().contains(&"approved"));
    });
}

#[test]
fn ix_does_not_report_completion_and_names_the_condition() {
    run(async {
        let (result, seen) = ix_done(true).await;
        let (text, status) = done(result);
        assert_eq!(status, Some(ActionStatus::Blocked));
        assert!(text.contains("NOT DELIVERED"), "{text}");
        assert!(blocked_with_the_reason(&seen));
    });
}

#[test]
fn ix_completes_as_before_when_nothing_is_outstanding() {
    run(async {
        let (result, seen) = ix_done(false).await;
        assert_eq!(done(result).1, None);
        assert!(seen.statuses().contains(&"approved"));
    });
}
