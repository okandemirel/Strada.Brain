//! `agents/autonomy/verifier-pipeline-unverifiable.ts`: a failure that nothing in this run can
//! verify.
//!
//! The exit is decided from recorded facts only, one row per input. It opens only when every
//! input allows it, and an input that cannot be read keeps the gate. The draft's words never
//! open it.

mod decision;
mod notice;
mod state;
mod tooling;

pub use decision::{
    DecisionEffect, DecisionInput, UnverifiableDecision, UnverifiableExitParams,
    decide_unverifiable_exit, draft_claims_check_passed,
};
pub use notice::{OfferedChecks, unverified_notice};
#[cfg(any(test, feature = "test-hooks"))]
pub use state::reset_unverifiable_state;
pub use state::{
    record_unverified_notice, take_unverified_notice, unverifiable_failure_check,
    unverifiable_run_key, with_unverified_notice,
};
pub use tooling::{
    ProjectRootScan, ROOT_NOT_PASSED, TOOLING_SOURCE, ToolsRoot, ToolsRootDeps, ToolsRootSource,
    VerificationToolingRecord, measure_verification_tooling, offer_unknown_because,
    with_tools_root,
};
