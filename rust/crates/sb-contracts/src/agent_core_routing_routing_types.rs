//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub enum ExecutionPhase {
    Executing,
    Planning,
    Reflecting,
    Replanning,
    Synthesis,
    ClarificationReview,
    CompletionReview,
    VisibilityReview,
    ConsensusReview,
    ShellReview,
}

#[derive(Clone)]
pub enum ExecutionRole {
    Planner,
    Executor,
    Reviewer,
    Synthesizer,
}

#[derive(Clone)]
pub enum ExecutionTraceSource {
    Synthesis,
    ClarificationReview,
    CompletionReview,
    VisibilityReview,
    ConsensusReview,
    ShellReview,
    SupervisorStrategy,
    ToolTurnAffinity,
}

#[derive(Clone)]
pub enum PhaseOutcomeStatus {
    Failed,
    Blocked,
    Approved,
    Continued,
    Replanned,
}

#[derive(Clone)]
pub enum VerifierDecision {
    Continue,
    Approve,
    Replan,
}

#[derive(Clone)]
pub enum PhaseVerdict {
    Retry,
    Clean,
    Failure,
}
