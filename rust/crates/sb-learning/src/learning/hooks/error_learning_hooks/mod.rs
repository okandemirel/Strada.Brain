//! `learning/hooks/error-learning-hooks.ts`: what connects error recovery with the learning
//! pipeline: learned solutions offered before an error is analysed, and what its resolution
//! teaches.
//!
//! `ErrorAnalysis`, `ErrorContext` and `ResolutionContext` are those of sb-contracts.

pub mod recovery;

pub use recovery::admission::{
    NON_APPLICATION_BETA, RECOVERY_MIN_MATCH_SCORE, RECOVERY_SAME_ERROR_MIN_SCORE,
    admitted_by_recovery,
};
pub use recovery::episodes::{MAX_TRACKED_ERRORS, TRACKED_ERROR_TTL_MS};
pub use recovery::hooks::{ErrorLearningHooks, RecoveryOffer};
pub use recovery::settlement::{ConfidenceMovement, FailedApplication, Reinforcement};
