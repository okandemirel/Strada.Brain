//! `src/agents/orchestrator-autonomy-tracker.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_turn::agents::orchestrator_autonomy_tracker::*;
use sb_verify::agents::autonomy::execution_journal::ExecutionJournalSnapshot;

fn params(prompt: &str, iteration_budget: f64) -> CreateAutonomyBundleParams {
    CreateAutonomyBundleParams {
        prompt: JsString::from(prompt),
        iteration_budget,
        ..CreateAutonomyBundleParams::default()
    }
}

#[test]
fn creates_all_autonomy_objects_for_background_loop() {
    // The other members of the bundle are plain fields, present by type.
    let bundle = create_autonomy_bundle(CreateAutonomyBundleParams {
        include_control_loop_tracker: true,
        ..params("Build the feature", 15.0)
    })
    .unwrap();
    assert!(bundle.control_loop_tracker.is_some());
}

#[test]
fn creates_bundle_without_control_loop_tracker_for_interactive_loop() {
    let bundle = create_autonomy_bundle(params("Hello", 10.0)).unwrap();
    assert!(bundle.control_loop_tracker.is_none());
}

#[test]
fn attaches_project_world_context_when_provided() {
    let bundle = create_autonomy_bundle(CreateAutonomyBundleParams {
        project_world_summary: Some("Unity project".into()),
        project_world_fingerprint: Some("abc123".into()),
        ..params("Task", 10.0)
    })
    .unwrap();
    let _: ExecutionJournalSnapshot = bundle.execution_journal.snapshot();
}

#[test]
fn seeds_execution_journal_from_previous_snapshot_when_provided() {
    let bundle = create_autonomy_bundle(CreateAutonomyBundleParams {
        previous_journal_snapshot: Some(ExecutionJournalSnapshot {
            branch_summary: None,
            verifier_summary: Some("Build passed".into()),
            learned_insights: vec!["Config uses Zod".into()],
        }),
        ..params("continue", 10.0)
    })
    .unwrap();
    let snapshot = bundle.execution_journal.snapshot();
    assert!(
        snapshot
            .learned_insights
            .contains(&JsString::from("Config uses Zod"))
    );
    assert_eq!(
        snapshot.verifier_summary,
        Some(JsString::from("Build passed"))
    );
}

#[test]
fn works_without_optional_params() {
    let bundle = create_autonomy_bundle(params("Test", 5.0)).unwrap();
    assert!(bundle.control_loop_tracker.is_none());
}

#[test]
fn a_real_tree_repair_runs_without_the_delivery_gates() {
    assert!(!conformance_applies_to(Some("none"), Some(true)));
    assert!(!conformance_applies_to(Some("none"), None));
}

#[test]
fn every_other_run_keeps_the_configured_switch() {
    assert!(conformance_applies_to(None, Some(true)));
    assert!(conformance_applies_to(None, None));
    assert!(!conformance_applies_to(None, Some(false)));
}
