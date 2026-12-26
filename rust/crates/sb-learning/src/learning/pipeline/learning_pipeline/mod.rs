//! `learning/pipeline/learning-pipeline.ts`: the core learning engine. It takes observations,
//! creates instincts and moves what they have earned.
//!
//! | module | holds |
//! |---|---|
//! | [`facade`] | the pipeline, its construction, lifecycle and getters |
//! | [`repair`] | what a tool call acted on, and the bar a rule must reach |
//! | [`run_credit`] | the credit and exposure a run collects, settled from its verdict |
//! | [`lifecycle`] | verdicts, trust, reactions and the status machine |
//! | [`creation`] | instinct creation and the cap on their number |
//! | [`miners`] | inline detection, the detection batch, auto resolutions |
//! | [`feedback`] | tool events, trajectories, teaching and corrections |
//! | [`maintenance`] | evolution, scope promotion and retention |
//! | [`knowledge_notes`] | the notes mirrored into the dev-knowledge vault |

pub mod creation;
pub mod facade;
pub mod feedback;
pub mod knowledge_notes;
pub mod lifecycle;
pub mod maintenance;
pub mod miners;
pub mod repair;
pub mod run_credit;

pub use creation::{ConsiderInstinct, NewInstinct};
pub use facade::{LearningPipeline, LearningPipelineError, SettlementBarrier, SettlementOptions};
pub use feedback::{CorrectionObservation, ToolUse, TrajectoryRecord};
pub use lifecycle::{PartialDimensions, TrustSignalParams, VerdictSubmission, WarningVerdict};
pub use maintenance::{EvolutionRun, ExposureSweep, HistoryPruned, ObservationSweep};
pub use miners::DetectionRun;
pub use repair::{
    RepairTarget, is_repair_of, is_unverified_repair_action, reachable_auto_evolve_bar,
    repair_target,
};
pub use run_credit::{
    GuidanceApplied, GuidanceJudgement, GuidanceNotApplied, GuidanceShown, TerminalVerdict,
};
