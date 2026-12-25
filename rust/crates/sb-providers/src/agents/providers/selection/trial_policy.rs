//! `agents/providers/selection/trial-policy.ts`: a passed newcomer is tried on low-risk work.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;

use sb_js::locale_compare;

use super::model_verdicts::{VerdictLabel, VerdictRecord};
use crate::agents::providers::dynamic_behavioral_profiles::MAX_EFFECTIVE_SAMPLES;
use crate::agents::providers::provider_behavioral_profiles::WorkloadType;

pub const TRIAL_EVERY: u32 = 5;
pub const TRIAL_MAX_VERDICTS: f64 = 10.0;
/// A model that keeps filing nothing stays unproven: its turns on a kind end here.
pub const TRIAL_MAX_RUNS: f64 = 30.0;

/// Counts the low-risk picks of each kind, in memory.
#[derive(Default)]
pub struct TrialCounter {
    picks: RefCell<HashMap<WorkloadType, u32>>,
}

impl TrialCounter {
    /// True for every fifth call of a kind.
    pub fn due(&self, kind: WorkloadType) -> bool {
        let mut picks = self.picks.borrow_mut();
        let next = picks.get(&kind).copied().unwrap_or(0) + 1;
        picks.insert(kind, next % TRIAL_EVERY);
        next == TRIAL_EVERY
    }
}

/// `bar` is the score that lets a newcomer replace the current model.
pub fn still_on_trial(verdicts: Option<&VerdictRecord>, bar: f64) -> bool {
    match verdicts {
        None => true,
        Some(v) if v.label == VerdictLabel::Unproven => true,
        Some(v) if v.label == VerdictLabel::Mixed => v.n < TRIAL_MAX_VERDICTS,
        Some(v) => v.label != VerdictLabel::Weak && v.n < MAX_EFFECTIVE_SAMPLES && v.score < bar,
    }
}

#[derive(Clone, Debug, Default)]
pub struct TrialEntry {
    pub n: f64,
    pub release_date: Option<String>,
}

/// The one with the most verdicts first, the newest release on a tie.
pub fn by_trial_order(a: &TrialEntry, b: &TrialEntry) -> f64 {
    let by_count = b.n - a.n;
    if by_count != 0.0 && !by_count.is_nan() {
        return by_count;
    }
    let date = |e: &TrialEntry| e.release_date.clone().unwrap_or_default();
    match locale_compare(&date(b), &date(a)) {
        Ordering::Less => -1.0,
        Ordering::Equal => 0.0,
        Ordering::Greater => 1.0,
    }
}
