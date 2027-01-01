//! `agents/autonomy/verifier-pipeline.ts`: the deterministic checks a draft passes before a run
//! may end.

mod checks;
mod draft_language;
mod evidence;
mod policy;
pub(crate) mod run_ledger;

pub use draft_language::{WORK_TASK_TYPES, draft_claims_work_done, is_terminal_failure_report};
pub use evidence::{
    ReviewTask, VerifierCheck, VerifierCheckStatus, VerifierName, VerifierPipelineDecision,
    VerifierPipelineEvidence, VerifierPipelineParams, VerifierPipelinePlan, VerifierPipelineResult,
    collect_verifier_pipeline_evidence,
};
#[cfg(any(test, feature = "test-hooks"))]
pub use policy::observed;
pub use policy::plan_verifier_pipeline;
#[cfg(any(test, feature = "test-hooks"))]
pub use policy::reset_no_work_evidence_gates;
