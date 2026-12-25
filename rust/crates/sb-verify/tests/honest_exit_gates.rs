//! `src/agents/autonomy/honest-exit-gates.test.ts`.

#![allow(clippy::unwrap_used)]

mod review_common;
mod self_verification_common;

use review_common::*;
use sb_contracts::agent_core::routing::routing_types::{TaskComplexity, TaskCriticality};
use sb_contracts::agents::agent_state::StepResult;
use sb_js::json::Object;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::verifier_pipeline::*;
use self_verification_common::{res, track};

const HONEST: &str = "I could not fix it: the remaining errors are in the vendor plugin under Assets/Plugins, which I must not edit. Blocked.";

fn plan(
    draft: &str,
    verifier: &mut SelfVerification,
    steps: &[(&str, bool, &str)],
) -> VerifierPipelinePlan {
    reset_no_work_evidence_gates();
    let steps: Vec<StepResult> = steps
        .iter()
        .enumerate()
        .map(|(i, (tool, ok, summary))| step(tool, *ok, summary, 61_000.0 + i as f64))
        .collect();
    let mut state = agent_state("Fix the compile errors", steps);
    state.iteration = 12.0;
    let gate = verifier
        .needs_verification()
        .then(|| verifier.get_prompt().unwrap());
    plan_verifier_pipeline(&VerifierPipelineParams {
        prompt: &js("Fix the compile errors"),
        draft: &js(draft),
        state: &state,
        task: &review_task(
            "debugging",
            TaskComplexity::Moderate,
            TaskCriticality::Medium,
        ),
        verification_state: &verifier.get_state(),
        build_verification_gate: gate.as_ref(),
        conformance_gate: None,
        log_entries: &[],
        chat_id: "chat-honest",
        task_started_at_ms: 2_000.0,
        build_tools_available: None,
        available_tool_names: None,
        project_path: None,
        tools_root: None,
    })
    .unwrap()
}

/// A verifier that has seen `rounds` different sets of console errors.
fn console_rounds(rounds: usize) -> SelfVerification {
    let mut verifier = SelfVerification::new();
    for i in 0..rounds {
        let error = format!(
            "Assets/Plugins/Vendor/Net.cs({},5): error CS0246: type not found",
            i + 1
        );
        track(
            &mut verifier,
            "unity_console_read",
            &Object::new(),
            &res(&format!("c{i}"), &error, false),
        );
    }
    verifier
}

const EDITED: &[(&str, bool, &str)] = &[("file_edit", true, "Edited Player.cs")];

fn console_gate(plan: &VerifierPipelinePlan) -> Option<String> {
    plan.checks
        .iter()
        .find(|c| c.name.as_str() == "unity-console")
        .and_then(|c| c.gate.as_ref())
        .map(|g| g.to_string_lossy())
}

mod the_unity_console_gate_can_give_up {
    use super::*;

    #[test]
    fn past_the_attempt_cap_an_honest_failure_report_ends_the_run() {
        let mut verifier = console_rounds(11);
        assert!(!verifier.has_unresolved_unity_errors());
        let result = plan(HONEST, &mut verifier, EDITED);
        assert_eq!(result.initial_decision.as_str(), "approve");
        assert_eq!(console_gate(&result), None);
    }

    #[test]
    fn past_the_attempt_cap_a_success_claim_is_no_longer_held_by_this_gate() {
        let result = plan("Fixed the errors.\nDONE", &mut console_rounds(11), EDITED);
        assert_eq!(console_gate(&result), None);
    }

    #[test]
    fn before_the_cap_this_gate_does_not_hold_an_honest_failure_report_either() {
        let result = plan(HONEST, &mut console_rounds(2), EDITED);
        assert_eq!(console_gate(&result), None);
    }

    #[test]
    fn under_the_cap_a_success_claim_over_console_errors_is_still_sent_back() {
        let result = plan("Fixed the errors.\nDONE", &mut console_rounds(2), EDITED);
        assert_eq!(result.initial_decision.as_str(), "continue");
        assert!(
            console_gate(&result)
                .unwrap()
                .contains("UNITY CONSOLE ERROR LOOP")
        );
    }
}

mod the_same_error_gate_does_not_argue_with_an_honest_failure_report {
    use super::*;

    const SAME: (&str, bool, &str) = (
        "unity_verify_change",
        false,
        "error CS0246: Vendor type not found",
    );

    #[test]
    fn three_identical_failures_and_a_failure_report_approved() {
        let result = plan(HONEST, &mut SelfVerification::new(), &[SAME, SAME, SAME]);
        assert_eq!(result.initial_decision.as_str(), "approve");
    }

    #[test]
    fn three_identical_failures_and_a_success_claim_replanned() {
        let result = plan(
            "Fixed.\nDONE",
            &mut SelfVerification::new(),
            &[SAME, SAME, SAME],
        );
        assert_eq!(result.initial_decision.as_str(), "replan");
    }
}
