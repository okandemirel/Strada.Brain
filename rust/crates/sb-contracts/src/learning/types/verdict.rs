//! Verdicts on trajectories.

use sb_js::JsString;
use sb_js::json::Object;

use super::{TrajectoryId, VerdictId};
use crate::open_union::open_union;

open_union!(JudgeType {
    Human = "human",
    Automated = "automated",
    Self_ = "self",
    Hybrid = "hybrid",
});

/// Each from 0 to 1.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VerdictDimensions {
    pub efficiency: f64,
    pub correctness: f64,
    pub quality: f64,
    pub best_practices: f64,
    pub innovation: Option<f64>,
    pub maintainability: Option<f64>,
    pub read_from: Object,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VerdictOverrides {
    pub manual_override: Option<bool>,
    pub previous_verdict_id: Option<VerdictId>,
    pub reason: Option<JsString>,
    pub read_from: Object,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub id: VerdictId,
    pub trajectory_id: TrajectoryId,
    pub judge_type: JudgeType,
    pub judge_id: String,
    pub score: f64,
    pub dimensions: VerdictDimensions,
    pub feedback: Option<JsString>,
    pub created_at: f64,
    pub overrides: Option<VerdictOverrides>,
}
