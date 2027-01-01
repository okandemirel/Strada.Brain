//! `end-turn-not-delivered.test.ts`. The original stubs `unmetDeliveryConditions`; here a real
//! guard over a game whose 36 captured frames are identical states the first condition, and a
//! scene without a `GameBootstrapper` the second (the guard cannot say `no playable level exists`).
#![allow(clippy::unwrap_used)]

mod w7t2_end_turn_support;

use std::rc::Rc;

use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agent_core::routing::routing_types::PhaseOutcomeStatus;
use sb_contracts::agents::agent_state::create_initial_state;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_turn::agents::orchestrator_end_turn_handler::*;
use sb_turn::agents::orchestrator_reflection_handler::types::{ActionStatus, LoopAction};
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};
use w7t2_end_turn_support::*;

const NOT_WIRED: &str = "this run wrote game code and the project is not a runnable game: no \
                         scene contains a GameBootstrapper — nothing will start the modules";
const NOT_DRAWN: &str =
    "the game has never been observed to render: all 36 captured frames are identical";

fn track(guard: &StradaConformanceGuard, tool: &str, key: &str, value: Value) {
    let input: Object = [(key, value)].into_iter().collect();
    guard
        .track_tool_call(tool, &input, false, &JsString::default(), None)
        .unwrap();
}

/// A run that wrote a script, played it and captured the same frame 36 times, asked about it
/// until no gate is raised.
fn unmet_guard(unbootstrapped_scene: bool) -> (tempfile::TempDir, Rc<StradaConformanceGuard>) {
    let dir = tempfile::tempdir().unwrap();
    let project = sb_log::node_fs::canonicalize(dir.path()).unwrap();
    let framework = StradaDepsStatus {
        core_installed: true,
        core_path: Some("/core".into()),
        ..StradaDepsStatus::default()
    };
    let guard = StradaConformanceGuard::new(
        Some(framework),
        ConformanceGuardOptions {
            enabled: Some(true),
            project_path: Some(project.to_string_lossy().into_owned()),
            ..ConformanceGuardOptions::default()
        },
    );
    let recordings = project.join("Recordings");
    std::fs::create_dir_all(&recordings).unwrap();
    for i in 0..36 {
        std::fs::write(recordings.join(format!("frame_{i:05}.png")), "same").unwrap();
    }
    if unbootstrapped_scene {
        std::fs::create_dir_all(project.join("Assets/Scenes")).unwrap();
        std::fs::write(project.join("Assets/Scenes/Main.unity"), "%YAML 1.1\n").unwrap();
    }
    let script = project.join("Assets/Scripts/Irrigation.cs");
    track(
        &guard,
        "file_write",
        "path",
        Value::from(script.to_string_lossy().as_ref()),
    );
    track(
        &guard,
        "unity_playmode_verify",
        "captureFrames",
        Value::Number(36.0),
    );
    let mut asked = 0;
    while guard.get_prompt().unwrap().is_some() {
        track(&guard, "file_read", "path", Value::from("a"));
        asked += 1;
        assert!(asked < 100, "the gates never give up");
    }
    (dir, Rc::new(guard))
}

struct Run {
    result: LoopAction,
    records: Records,
}

async fn run(guard: Rc<StradaConformanceGuard>) -> Run {
    let mut f = fixture(
        "build the game",
        Some("Implemented the irrigation module and its tests."),
        task(UNLISTED),
    );
    f.core.strada_conformance = guard;
    f.core.intervention_deps = Rc::new(Deps { strict: true });
    let records = Rc::clone(&f.records);
    let ctx = BgEndTurnContext {
        core: f.core,
        bg: f.bg,
        task_classification: None,
        daemon_mode: None,
    };
    let result = sb_rt::start(handle_bg_end_turn(create_initial_state(js("")), ctx))
        .await
        .unwrap();
    Run { result, records }
}

/// The run over the one condition.
async fn not_drawn() -> Run {
    let (_dir, guard) = unmet_guard(false);
    assert_eq!(guard.unmet_delivery_conditions().unwrap(), [NOT_DRAWN]);
    run(guard).await
}

#[test]
fn does_not_report_completion() {
    world(async {
        let out = not_drawn().await;
        let (_, status, _) = done(&out.result).expect("done");
        assert_eq!(status, Some(ActionStatus::Blocked));
    });
}

#[test]
fn names_the_condition_in_what_the_user_reads() {
    world(async {
        let (text, ..) = done(&not_drawn().await.result).expect("expected done");
        assert!(text.contains("NOT DELIVERED"), "{text}");
        assert!(
            text.contains("all 36 captured frames are identical"),
            "{text}"
        );
    });
}

#[test]
fn keeps_the_work_the_run_did_report() {
    world(async {
        let (text, ..) = done(&not_drawn().await.result).expect("expected done");
        assert!(text.contains("Implemented the irrigation module"), "{text}");
    });
}

#[test]
fn records_the_phase_as_blocked_with_the_reason() {
    world(async {
        let out = not_drawn().await;
        assert!(out.records.borrow().iter().any(|r| {
            r.status == PhaseOutcomeStatus::Blocked && r.reason == Some(js(NOT_DRAWN))
        }));
    });
}

#[test]
fn lists_every_condition_when_more_than_one_is_outstanding() {
    world(async {
        let (_dir, guard) = unmet_guard(true);
        let unmet = guard.unmet_delivery_conditions().unwrap();
        assert_eq!(unmet, [NOT_DRAWN, NOT_WIRED]);
        let (text, ..) = done(&run(guard).await.result).expect("expected done");
        for condition in &unmet {
            assert!(text.contains(condition.as_str()), "{condition}: {text}");
        }
        assert!(
            text.contains("all 36 captured frames are identical"),
            "{text}"
        );
    });
}

#[test]
fn a_run_with_nothing_outstanding_completes_exactly_as_before() {
    world(async {
        let out = run(silent_guard()).await;
        let (text, status, _) = done(&out.result).expect("done");
        assert_eq!(status, None);
        assert!(!text.contains("NOT DELIVERED"), "{text}");
        assert!(statuses(&out.records).contains(&PhaseOutcomeStatus::Approved));
    });
}
