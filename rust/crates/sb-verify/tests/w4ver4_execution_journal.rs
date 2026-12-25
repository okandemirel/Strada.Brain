//! `src/agents/autonomy/execution-journal.test.ts`.

#![allow(clippy::unwrap_used)]

mod w4ver4_common;

use sb_contracts::agents::agent_state::{AgentPhase, create_initial_state};
use sb_js::JsString;
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;
use w4ver4_common::{members, s, step_result, verifier_result};

const WORLD: &str =
    "root=/projects/MyGame | modules=Castle | systems=9 | services=2 | components=14";
const FINGERPRINT: &str = "root projects mygame modules castle systems 9 services 2 components 14";

fn js(text: &str) -> JsString {
    text.into()
}

fn verdict(
    decision: &str,
    summary: &str,
    gate: &str,
) -> sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelineResult {
    verifier_result(&members([
        ("decision", Some(s(decision))),
        ("summary", Some(s(summary))),
        ("gate", Some(s(gate))),
    ]))
}

#[test]
fn builds_replanning_context_from_failed_approaches_and_verifier_memory() {
    let prompt = js("Fix the Unity level regression");
    let mut journal = ExecutionJournal::new(&prompt);
    journal.attach_project_world_context(&js(WORLD), &js(FINGERPRINT));
    let mut state = create_initial_state(prompt);
    state.phase = AgentPhase::Executing;
    state.plan = Some(js(
        "1. Inspect Level_031\n2. Assume the YAML is valid\n3. Report success",
    ));
    let mut read = step_result("file_read", true);
    read.summary = js("Read Level_031.asset");
    read.timestamp = 1.0;
    let mut console = step_result("unity_console", false);
    console.summary = js("Editor still reports a null ScriptableObject payload");
    console.timestamp = 2.0;
    state.step_results = vec![read, console];
    state.last_reflection = Some(js(
        "The current path did not explain why Unity still sees an empty asset.",
    ));

    journal.record_plan(state.plan.as_ref());
    journal
        .record_verifier_result(&verdict(
            "replan",
            "The current path inspected the file but did not verify the live failing behavior.",
            "[VERIFIER PIPELINE: REPLAN REQUIRED]\n\nRequired actions:\n- Reproduce the failing Unity path.\n- Compare the serialized asset against runtime behavior.",
        ))
        .unwrap();
    journal.begin_replan(
        &state,
        &js("Verifier requested a new approach around the concrete Unity failure path."),
    );

    let prompt = journal
        .build_prompt_section(&AgentPhase::Replanning)
        .to_string_lossy();
    for part in [
        "Execution Journal",
        "Current branch: branch-1",
        "Project/world anchor: root=/projects/MyGame",
        "Latest verifier result",
        "Avoid repeating exhausted strategies",
        "Required verifier actions",
    ] {
        assert!(prompt.contains(part), "{part}\n{prompt}");
    }
}

#[test]
fn seeds_from_a_previous_snapshot_preserving_insights_and_verifier_summary() {
    let mut original = ExecutionJournal::new(&js("original task"));
    original
        .record_verifier_result(&verdict(
            "replan",
            "Config uses Zod validation",
            "[VERIFIER PIPELINE: REPLAN REQUIRED]",
        ))
        .unwrap();
    let insight = js("Verifier pipeline: Config uses Zod validation");
    let snapshot = original.snapshot();
    assert!(snapshot.learned_insights.contains(&insight));
    assert_eq!(
        snapshot.verifier_summary,
        Some(js("Config uses Zod validation"))
    );

    let mut seeded = ExecutionJournal::new(&js("follow-up task"));
    seeded.seed_from_snapshot(&snapshot);
    let seeded = seeded.snapshot();
    assert!(seeded.learned_insights.contains(&insight));
    assert_eq!(
        seeded.verifier_summary,
        Some(js("Config uses Zod validation"))
    );
}

#[test]
fn exports_a_compact_snapshot_for_persistent_execution_memory() {
    let mut journal = ExecutionJournal::new(&js("Investigate the broken Unity level import"));
    journal.attach_project_world_context(&js(WORLD), &js(FINGERPRINT));
    journal
        .record_verifier_result(&verdict(
            "continue",
            "Need to inspect the serialized asset and live runtime behavior together.",
            "[VERIFIER PIPELINE: CONTINUE REQUIRED]",
        ))
        .unwrap();

    let snapshot = journal.snapshot();
    let summary = snapshot.verifier_summary.unwrap().to_string_lossy();
    assert!(summary.contains("serialized asset"));
    assert!(!snapshot.learned_insights.is_empty());
    let branch = snapshot.branch_summary.unwrap().to_string_lossy();
    assert!(branch.contains("Branch root"));
    assert!(branch.contains("world anchor: root=/projects/MyGame"));
}
