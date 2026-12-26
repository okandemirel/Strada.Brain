//! `agents/orchestrator-intervention-pipeline.ts`: the clarification, visibility, verifier and
//! loop-recovery chain both loops run through.

pub mod deps;
pub mod loop_recovery;
pub mod review;

pub use deps::{
    ExecutionTraceRecord, InterventionDeps, PhaseOutcomeCallParams, PhaseTelemetryRequest,
    RuntimeArtifactEvaluation, SynthesisParams, ToolExecutionMode, ToolExecutionOptions,
    UsageHandler, VisibilityReviewParams, VisibilityReviewResult,
};
pub use loop_recovery::delegation::{
    DelegationKind, is_novel_loop_recovery_action, selected_delegation,
};
pub use loop_recovery::messages::build_loop_recovery_checkpoint_message;
pub use loop_recovery::state_machine::{
    LoopRecoveryParams, MeasuredProgress, build_loop_recovery_gate,
    handle_background_loop_recovery, measured_progress_since,
};
pub use review::clarification::{
    ClarificationReviewParams, LoopRecoveryReviewParams, resolve_loop_recovery_review,
    review_clarification,
};
pub use review::verifier::{
    ExecutionMode, VerifierInterventionParams, resolve_verifier_intervention,
};
pub use review::visible_draft::{
    DraftClarificationParams, VisibleDraftParams, resolve_draft_clarification_intervention,
    resolve_visible_draft_decision,
};
use std::rc::Rc;

use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunResult, WorkerToolTrace};
use sb_contracts::{AppError, ContractError};
use sb_js::{JsError, JsString};
use sb_log::NotInitialized;
use sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelineResult;

use crate::agents::orchestrator_loop_utils::LoopError;

/// What the chain can fail with. Each is the message the original's throw carried.
///
/// A started call's result is read by whoever awaits it, so the errors that cannot be copied are
/// shared.
#[derive(Clone, Debug, thiserror::Error)]
pub enum InterventionError {
    /// A collaborator threw.
    #[error("{}", .0.message)]
    App(#[from] AppError),
    #[error("{0}")]
    Js(#[from] JsError),
    #[error("{0}")]
    Logger(Rc<NotInitialized>),
    #[error("{0}")]
    Contract(Rc<ContractError>),
    #[error("{0}")]
    Loop(Rc<LoopError>),
    #[error("{0}")]
    Conformance(Rc<sb_verify::agents::autonomy::strada_conformance::Error>),
}

macro_rules! shared_from {
    ($($variant:ident: $source:ty),* $(,)?) => {$(
        impl From<$source> for InterventionError {
            fn from(error: $source) -> Self {
                Self::$variant(Rc::new(error))
            }
        }
    )*};
}
shared_from!(
    Logger: NotInitialized,
    Contract: ContractError,
    Loop: LoopError,
    Conformance: sb_verify::agents::autonomy::strada_conformance::Error,
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifierInterventionKind {
    Approve,
    Continue,
    Replan,
}

impl VerifierInterventionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Continue => "continue",
            Self::Replan => "replan",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VerifierIntervention {
    pub kind: VerifierInterventionKind,
    pub gate: Option<JsString>,
    pub result: VerifierPipelineResult,
    /// `result.summary` with any split surrogate pair kept.
    pub summary: JsString,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopRecoveryAction {
    None,
    Continue,
    Replan,
    Blocked,
}

impl LoopRecoveryAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Continue => "continue",
            Self::Replan => "replan",
            Self::Blocked => "blocked",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoopRecoveryIntervention {
    pub action: LoopRecoveryAction,
    pub gate: Option<JsString>,
    pub message: Option<JsString>,
    pub summary: Option<JsString>,
    pub review_unavailable: Option<bool>,
}

impl LoopRecoveryIntervention {
    pub fn of(action: LoopRecoveryAction) -> Self {
        Self {
            action,
            gate: None,
            message: None,
            summary: None,
            review_unavailable: None,
        }
    }
}

/// The per-run accumulation the shared handlers write and the result projection reads back.
#[derive(Clone, Debug, Default)]
pub struct WorkerRunCollector {
    pub tool_trace: Vec<WorkerToolTrace>,
    pub child_worker_results: Vec<WorkerRunResult>,
    pub verifier_result: Option<VerifierPipelineResult>,
    /// `verifierResult.summary` with any split surrogate pair kept.
    pub verifier_summary: Option<JsString>,
}
