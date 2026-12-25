//! The events of `learning/types.ts` that the event map carries; the rest of the file belongs
//! to a later unit.

use sb_js::JsString;

use crate::learning_types::{Instinct, InstinctStatus};

/// `` `instinct_${string}` ``.
pub type InstinctId = String;

/// An instinct moved between statuses.
#[derive(Clone)]
pub struct InstinctLifecycleEvent {
    pub instinct: Instinct,
    pub from_status: InstinctStatus,
    pub to_status: InstinctStatus,
    pub reason: JsString,
    pub timestamp: f64,
}

/// An instinct was promoted in scope.
#[derive(Clone)]
pub struct InstinctScopeEvent {
    pub instinct: Instinct,
    pub project_path: String,
    pub promoted_to_universal: bool,
    pub distinct_project_count: f64,
    pub timestamp: f64,
}

/// Duplicate instincts were merged.
#[derive(Clone)]
pub struct InstinctMergedEvent {
    pub winner: Instinct,
    pub loser_id: InstinctId,
    pub reason: JsString,
    pub timestamp: f64,
}

/// An instinct was filtered out by its age.
#[derive(Clone, Debug, PartialEq)]
pub struct InstinctAgeExpiredEvent {
    pub instinct_id: InstinctId,
    pub age_days: f64,
    pub max_age_days: f64,
    pub timestamp: f64,
}
