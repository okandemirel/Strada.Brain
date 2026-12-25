//! `learning/scoring/confidence-scorer.ts`: the stored Beta posterior mean alpha / (alpha + beta)
//! that lifecycle, ranking and intervention decisions read.

use sb_contracts::learning::types::{Instinct, InstinctStatus};

use crate::host::date_now;

/// What a reaction or task outcome adds to the evidence: a fraction of one observation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Evidence {
    pub alpha_delta: f64,
    pub beta_delta: f64,
}

/// `EVIDENCE_WEIGHTS`.
#[allow(non_snake_case)]
pub mod EVIDENCE_WEIGHTS {
    use super::Evidence;

    /// Thumbs-up: half an observed success.
    pub const REACTION_UP: Evidence = Evidence {
        alpha_delta: 0.5,
        beta_delta: 0.0,
    };
    /// Thumbs-down: one observed failure.
    pub const REACTION_DOWN: Evidence = Evidence {
        alpha_delta: 0.0,
        beta_delta: 1.0,
    };
    /// A task the instinct informed succeeded.
    pub const OUTCOME_SUCCESS: Evidence = Evidence {
        alpha_delta: 0.25,
        beta_delta: 0.0,
    };
    /// A task the instinct informed failed.
    pub const OUTCOME_FAILURE: Evidence = Evidence {
        alpha_delta: 0.0,
        beta_delta: 0.5,
    };
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConfidenceScorerConfig {
    /// Accepted and not read.
    pub confidence_weights: Option<Vec<f64>>,
    /// Default 1.
    pub prior_alpha: Option<f64>,
    /// Default 1.
    pub prior_beta: Option<f64>,
}

/// `ConfidenceScorer`.
#[derive(Clone, Debug)]
pub struct ConfidenceScorer {
    prior_alpha: f64,
    prior_beta: f64,
}

#[derive(Clone, Copy)]
struct Posterior {
    alpha: f64,
    beta: f64,
}

/// `Math.min` and `Math.max`, which keep `NaN`.
fn min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

fn max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

impl Default for ConfidenceScorer {
    fn default() -> Self {
        Self::new(ConfidenceScorerConfig::default())
    }
}

impl ConfidenceScorer {
    pub fn new(config: ConfidenceScorerConfig) -> Self {
        ConfidenceScorer {
            prior_alpha: config.prior_alpha.unwrap_or(1.0),
            prior_beta: config.prior_beta.unwrap_or(1.0),
        }
    }

    /// The instinct after a success or failure observation. A permanent one is unchanged.
    pub fn update_confidence(
        &self,
        instinct: &Instinct,
        success: bool,
        verdict_score: Option<f64>,
    ) -> Instinct {
        if instinct.status == InstinctStatus::Permanent {
            return instinct.clone();
        }
        let stats = &instinct.stats;
        let times_suggested = stats.times_suggested + 1.0;
        let times_applied = stats.times_applied + if success { 1.0 } else { 0.0 };
        let times_failed = stats.times_failed + if success { 0.0 } else { 1.0 };
        let total = times_applied + times_failed;
        let success_rate = if total > 0.0 {
            times_applied / total
        } else {
            0.0
        };

        let next = self.next_evidence(
            self.starting_evidence(instinct),
            success,
            verdict_score,
            times_applied,
            success_rate,
        );

        let mut out = instinct.clone();
        out.stats.times_suggested = times_suggested;
        out.stats.times_applied = times_applied;
        out.stats.times_failed = times_failed;
        out.stats.success_rate = success_rate;
        out.confidence = next.alpha / (next.alpha + next.beta);
        out.bayesian_alpha = Some(next.alpha);
        out.bayesian_beta = Some(next.beta);
        out.updated_at = date_now();
        out
    }

    /// Evidence that did not come from applying the instinct: only alpha, beta and the
    /// confidence move. A permanent instinct is unchanged.
    pub fn apply_evidence(&self, instinct: &Instinct, evidence: Evidence) -> Instinct {
        if instinct.status == InstinctStatus::Permanent {
            return instinct.clone();
        }
        let current = self.starting_evidence(instinct);
        let alpha = current.alpha + max(0.0, evidence.alpha_delta);
        let beta = current.beta + max(0.0, evidence.beta_delta);
        let mut out = instinct.clone();
        out.confidence = alpha / (alpha + beta);
        out.bayesian_alpha = Some(alpha);
        out.bayesian_beta = Some(beta);
        out.updated_at = date_now();
        out
    }

    /// The confidence a rule with no prior evidence reaches after `runs` clean applications.
    pub fn confidence_after_clean_runs(&self, runs: f64, verdict_score: f64) -> f64 {
        let mut evidence = Posterior {
            alpha: self.prior_alpha,
            beta: self.prior_beta,
        };
        let mut applied = 1.0;
        while applied <= runs {
            evidence = self.next_evidence(evidence, true, Some(verdict_score), applied, 1.0);
            applied += 1.0;
        }
        evidence.alpha / (evidence.alpha + evidence.beta)
    }

    /// The counts an update starts from: the stored alpha and beta, or those the stored
    /// confidence stands for.
    fn starting_evidence(&self, instinct: &Instinct) -> Posterior {
        if let (Some(alpha), Some(beta)) = (instinct.bayesian_alpha, instinct.bayesian_beta) {
            return Posterior { alpha, beta };
        }
        let strength = self.prior_alpha + self.prior_beta;
        let mean = if instinct.confidence.is_finite() {
            min(1.0, max(0.0, instinct.confidence))
        } else {
            self.prior_alpha / strength
        };
        Posterior {
            alpha: mean * strength + instinct.stats.times_applied,
            beta: (1.0 - mean) * strength + instinct.stats.times_failed,
        }
    }

    /// One observation's worth of verdict-weighted evidence.
    fn next_evidence(
        &self,
        current: Posterior,
        success: bool,
        verdict_score: Option<f64>,
        times_applied: f64,
        success_rate: f64,
    ) -> Posterior {
        let Posterior {
            mut alpha,
            mut beta,
        } = current;
        match verdict_score {
            Some(score) => {
                alpha += score;
                beta += 1.0 - score;
            }
            None if success => alpha += 1.0,
            None => beta += 1.0,
        }
        // Three or more applications with a high success rate accelerate the evidence.
        if success && times_applied >= 3.0 && success_rate >= 0.8 {
            alpha += min(0.15, (success_rate - 0.8) * 0.75);
        }
        Posterior { alpha, beta }
    }
}

/// What `getVerdictScore` gives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VerdictScore {
    pub success: bool,
    pub verdict_score: f64,
}

/// The weighted verdict of a tool result: a clean success 0.9, one after retries 0.6, a failure
/// 0.2.
pub fn get_verdict_score(success: bool, retry_count: Option<f64>) -> VerdictScore {
    let none = retry_count.is_none_or(|r| r == 0.0 || r.is_nan());
    let (success, verdict_score) = if success && none {
        (true, 0.9)
    } else if success && retry_count.is_some_and(|r| r > 0.0) {
        (true, 0.6)
    } else {
        (false, 0.2)
    };
    VerdictScore {
        success,
        verdict_score,
    }
}
