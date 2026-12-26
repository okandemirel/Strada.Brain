//! `agent-core/routing/phase-verdict.test.ts`.

use sb_contracts::agent_core::routing::routing_types::{
    PhaseOutcomeStatus, PhaseVerdict, VerifierDecision,
};
use sb_kernel::agent_core::routing::phase_verdict::*;

fn verdict(label: PhaseVerdict, score: f64) -> Option<DerivedPhaseVerdict> {
    Some(DerivedPhaseVerdict { label, score })
}

#[test]
fn derives_clean_verdicts_for_approved_phases() {
    let approved = Some(PhaseOutcomeStatus::Approved);
    assert_eq!(
        derive_phase_verdict(approved, Some(VerifierDecision::Approve)),
        verdict(PhaseVerdict::Clean, 1.0)
    );
    assert_eq!(
        derive_phase_verdict(approved, None),
        verdict(PhaseVerdict::Clean, 0.9)
    );
}

#[test]
fn derives_retry_and_failure_verdicts_for_continued_and_failed_phases() {
    assert_eq!(
        derive_phase_verdict(
            Some(PhaseOutcomeStatus::Continued),
            Some(VerifierDecision::Continue)
        ),
        verdict(PhaseVerdict::Retry, 0.62)
    );
    assert_eq!(
        derive_phase_verdict(
            Some(PhaseOutcomeStatus::Replanned),
            Some(VerifierDecision::Replan)
        ),
        verdict(PhaseVerdict::Failure, 0.18)
    );
    assert_eq!(
        derive_phase_verdict(Some(PhaseOutcomeStatus::Failed), None),
        verdict(PhaseVerdict::Failure, 0.0)
    );
}

#[test]
fn falls_back_to_a_neutral_score_when_no_status_exists() {
    assert_eq!(score_phase_verdict_fallback(None, None), 0.55);
}
