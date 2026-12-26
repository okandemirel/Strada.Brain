//! `learning/index.ts`: experience replay and pattern learning. The system observes tool
//! results, learns reusable instincts with a confidence score, and materializes runtime
//! artifacts from the best of them.
//!
//! What the directory's README says that still holds:
//!
//! - Error-pattern learning uses structured signatures only. A failed tool result carries a
//!   category from the closed enum, a code only of a strict diagnostic shape, a
//!   project-relative file and a line; the message is a template, never tool output. The
//!   pipeline runs the same check again before it records a pattern or creates a "recurring
//!   error" instinct (the same coded error three times in one session's window).
//! - Errors and outcomes reach [`hooks`] and [`pipeline`]; the pipeline matches them against
//!   stored patterns ([`matching`]), scores them ([`scoring`]), stores them ([`storage`]) and
//!   keeps the artifacts ([`runtime_artifact_manager`]). Detection happens at each tool
//!   result; `start` drains what was left unprocessed once. Evolution runs on a timer that
//!   `start` sets, and at boot when bootstrap calls `tick_evolution` after the project path is
//!   set, so that artifacts carry their project's scope.
//! - A status moves proposed to active, then to permanent; cooling leads to deprecated, and a
//!   permanent rule that keeps being wrong is quarantined ([`pipeline`]).
//! - Trust ([`intervention`]) starts at `new` and moves only on explicit human signals:
//!   an approval reaches `suggest_only`, three approvals without a rejection in the last ten
//!   judged uses `warn_enabled` (the ceiling); a rejection steps down. A signal counts once
//!   per person and run, only from the run's requester, and only for a run that applied the
//!   instinct or showed its warning. `auto_enabled` belongs to seeded rules, whose trust the
//!   ladder does not change.
//! - A reaction judges the response it is on ([`feedback`]): a sent response is recorded under
//!   the message's id for 7 days (at most 5,000), and a reaction on a message without a record
//!   teaches nothing.

pub mod chains;
pub mod feedback;
pub mod hooks;
pub mod intervention;
pub mod ledger;
pub mod matching;
pub mod pipeline;
pub mod project_scope;
pub mod runtime_artifact_manager;
pub mod scoring;
pub mod seeds;
pub mod storage;

pub use hooks::error_learning_hooks::ErrorLearningHooks;
pub use matching::pattern_matcher::{PatternMatcher, embedder_from_provider};
pub use pipeline::learning_pipeline::LearningPipeline;
pub use runtime_artifact_manager::{
    RuntimeArtifactEvaluationInput, RuntimeArtifactManager, RuntimeArtifactMatches,
    create_project_scope_fingerprint, project_scope_matches,
};
pub use sb_contracts::learning::hooks::error_learning_hooks::{ErrorContext, ResolutionContext};
pub use sb_contracts::learning::types::{
    CONFIDENCE_THRESHOLDS, ContextCondition, DEFAULT_LEARNING_CONFIG, ErrorDetails, ErrorPattern,
    Instinct, InstinctStats, InstinctStatus, InstinctType, LearningConfig, Observation,
    PatternMatch, PatternMatchInput, RuntimeArtifact, RuntimeArtifactKind, RuntimeArtifactState,
    Trajectory, TrajectoryOutcome, TrajectoryPhaseReplay, TrajectoryReplayContext, TrajectoryStep,
    TrajectoryStepResult, Verdict, VerdictDimensions,
};
pub use scoring::confidence_scorer::{ConfidenceScorer, get_verdict_score};
pub use storage::learning_storage::{LearningStats, LearningStorage};
