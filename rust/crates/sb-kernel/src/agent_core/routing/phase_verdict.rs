//! `agent-core/routing/phase-verdict.ts`.

use sb_contracts::agent_core::routing::routing_types::{
    PhaseOutcomeStatus, PhaseVerdict, VerifierDecision,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DerivedPhaseVerdict {
    pub label: PhaseVerdict,
    pub score: f64,
}

pub fn derive_phase_verdict(
    status: Option<PhaseOutcomeStatus>,
    verifier_decision: Option<VerifierDecision>,
) -> Option<DerivedPhaseVerdict> {
    let said = |decision| verifier_decision == Some(decision);
    let (label, score) = match status? {
        PhaseOutcomeStatus::Approved => (
            PhaseVerdict::Clean,
            if said(VerifierDecision::Approve) {
                1.0
            } else {
                0.9
            },
        ),
        PhaseOutcomeStatus::Continued => (
            PhaseVerdict::Retry,
            if said(VerifierDecision::Continue) {
                0.62
            } else {
                0.55
            },
        ),
        PhaseOutcomeStatus::Replanned => (
            PhaseVerdict::Failure,
            if said(VerifierDecision::Replan) {
                0.18
            } else {
                0.12
            },
        ),
        PhaseOutcomeStatus::Blocked => (PhaseVerdict::Failure, 0.08),
        PhaseOutcomeStatus::Failed => (PhaseVerdict::Failure, 0.0),
    };
    Some(DerivedPhaseVerdict { label, score })
}

pub fn score_phase_verdict_fallback(
    status: Option<PhaseOutcomeStatus>,
    verifier_decision: Option<VerifierDecision>,
) -> f64 {
    derive_phase_verdict(status, verifier_decision).map_or(0.55, |verdict| verdict.score)
}
