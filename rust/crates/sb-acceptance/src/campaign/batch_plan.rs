//! `campaign/batch-plan.ts`: which sessions one round asks for, and the allowance of each.
//!
//! The original's `budgetMs` and `cap` inputs are not here: no caller passes them.

use sb_js::number::{number_to_string, round};

use super::producer_evidence::{
    DEFAULT_BOOT_DEADLINE_SECONDS, DEFAULT_SESSION_DEADLINE_SECONDS, MAX_SESSIONS_PER_RUN,
    PLAY_RUN_BUDGET_MS, next_session_batch, sessions_that_fit_one_run,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BatchPlanInput {
    /// Sessions the game reports, when known for this artifact; unknown means discover.
    pub catalogue: Option<f64>,
    /// Sessions already played to an outcome on this artifact.
    pub played: Vec<f64>,
    /// The document's longest legitimate round: the floor no trim goes below.
    pub round_seconds: Option<f64>,
    /// The allowance proposed for one session, headroom included.
    pub deadline_seconds: Option<f64>,
    pub boot_seconds: Option<f64>,
}

/// What one of the three runnable plans asks for.
#[derive(Clone, Debug, PartialEq)]
pub struct BatchRequest {
    pub sessions: String,
    pub deadline_seconds: f64,
    pub trimmed: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BatchPlan {
    /// The catalogue is unknown.
    Discover(BatchRequest),
    /// The next sessions nobody has played.
    Batch(BatchRequest),
    /// Everything is played: a re-measurement of the first batch.
    Covered(BatchRequest),
    /// No allowance that respects the document's round fits one run.
    Unfit { reason: String },
}

impl BatchPlan {
    /// The original's `kind`.
    pub fn kind(&self) -> &'static str {
        match self {
            BatchPlan::Discover(_) => "discover",
            BatchPlan::Batch(_) => "batch",
            BatchPlan::Covered(_) => "covered",
            BatchPlan::Unfit { .. } => "unfit",
        }
    }

    /// The request of a plan that can run.
    pub fn request(&self) -> Option<&BatchRequest> {
        match self {
            BatchPlan::Discover(r) | BatchPlan::Batch(r) | BatchPlan::Covered(r) => Some(r),
            BatchPlan::Unfit { .. } => None,
        }
    }
}

/// `Math.min` and `Math.max`, which keep a NaN.
fn min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

/// The largest per-session allowance one run's budget can hold, at this boot allowance.
pub fn largest_deadline_that_fits(boot_seconds: f64, budget_ms: Option<f64>) -> f64 {
    let budget_ms = budget_ms.unwrap_or(PLAY_RUN_BUDGET_MS);
    let overhead = (boot_seconds + 15.0) * 1000.0 + 30_000.0;
    ((budget_ms - overhead) / 1000.0).floor() - 5.0
}

pub fn plan_session_batch(input: &BatchPlanInput) -> BatchPlan {
    let boot = input.boot_seconds.unwrap_or(DEFAULT_BOOT_DEADLINE_SECONDS);
    let mut deadline = input
        .deadline_seconds
        .unwrap_or(DEFAULT_SESSION_DEADLINE_SECONDS);
    let mut trimmed = None;
    let mut fits = sessions_that_fit_one_run(deadline, boot, None);
    if fits == 0.0 {
        // The headroom is optional; the round is not.
        let largest = largest_deadline_that_fits(boot, None);
        let floor = input
            .round_seconds
            .unwrap_or(DEFAULT_SESSION_DEADLINE_SECONDS);
        if largest >= floor {
            trimmed = Some(format!(
                "the per-session allowance was trimmed from {} s to {} s so that one session fits one run",
                number_to_string(deadline),
                number_to_string(largest),
            ));
            deadline = largest;
            fits = 1.0;
        } else {
            let budget_seconds = round(PLAY_RUN_BUDGET_MS / 1000.0);
            return BatchPlan::Unfit {
                reason: format!(
                    "a round of {} s cannot be played in one run: one session needs more than the {} s a run may take \
                     ({} s is the largest allowance that fits with a {} s boot), and no resumable run is available — \
                     the play-through cannot be measured as this document is written",
                    number_to_string(floor),
                    number_to_string(budget_seconds),
                    number_to_string(largest),
                    number_to_string(boot),
                ),
            };
        }
    }
    let request = |sessions: String| BatchRequest {
        sessions,
        deadline_seconds: deadline,
        trimmed: trimmed.clone(),
    };
    let Some(catalogue) = input.catalogue else {
        // Discovery is one session: it tells the catalogue for the next batch.
        return BatchPlan::Discover(request("1".to_owned()));
    };
    let smallest = min(min(MAX_SESSIONS_PER_RUN, fits), catalogue);
    let batch_size = if smallest.is_nan() {
        smallest
    } else {
        smallest.max(1.0)
    };
    if let Some(next) = next_session_batch(catalogue, &input.played, batch_size) {
        return BatchPlan::Batch(request(next));
    }
    BatchPlan::Covered(request(format!(
        "1-{}",
        number_to_string(min(batch_size, catalogue))
    )))
}
