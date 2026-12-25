//! `agents/autonomy/self-verification.ts`: tracks file mutations and verification state, so code
//! changes are validated before a task is declared complete.

mod build_board;
mod debt_state;
mod gate_prompt;
mod mutation_detector;
mod shell_classifier;
mod verdict;

pub use build_board::{GlobalBuildState, get_latest_global_build_state};
pub use debt_state::{MAX_UNITY_ERROR_ATTEMPTS, SelfVerification, VerificationState};
pub use mutation_detector::looks_like_test_file;
pub use shell_classifier::{ShellRun, VerdictResult, shell_verification, tool_reports_verdict};
pub use verdict::{
    ConclusiveOptions, OutputVerdict, verification_is_conclusive, verifier_output_verdict,
};
