//! `src/learning/scoring/confidence-scorer.test.ts`.
//!
//! The five-factor model is not ported. The scorer's `getInterventionTier` method only gave
//! back the function of `intervention-types`, so its two cases call that function.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn2_a;

use sb_contracts::learning::types::{Instinct, InstinctStatus, InterventionTier};
use sb_learning::learning::intervention::intervention_types::get_intervention_tier;
use sb_learning::learning::scoring::confidence_scorer::*;

fn base() -> Instinct {
    let mut base = lrn2_a::instinct(
        "test-1",
        "CS0246: The type or namespace name",
        "Add using directive",
        0.5,
    );
    base.status = InstinctStatus::Proposed;
    base
}

fn update(instinct: &Instinct, success: bool, verdict: Option<f64>) -> Instinct {
    ConfidenceScorer::default().update_confidence(instinct, success, verdict)
}

/// `toBeCloseTo(expected, 5)`.
fn close(got: f64, expected: f64) {
    assert!((got - expected).abs() < 5e-6, "{got} != {expected}");
}

/// Alpha, beta and the confidence after one observation.
fn posterior(got: &Instinct, alpha: f64, beta: f64, confidence: f64) {
    close(got.bayesian_alpha.unwrap(), alpha);
    close(got.bayesian_beta.unwrap(), beta);
    close(got.confidence, confidence);
}

#[test]
fn should_increase_confidence_on_success() {
    assert!(update(&base(), true, None).confidence > 0.5);
}

#[test]
fn should_decrease_confidence_on_failure() {
    assert!(update(&base(), false, None).confidence < 0.5);
}

#[test]
fn should_update_success_rate_correctly() {
    let first = update(&base(), true, None);
    assert_eq!(first.stats.times_applied, 1.0);
    assert_eq!(first.stats.times_failed, 0.0);
    assert_eq!(first.stats.success_rate, 1.0);

    let second = update(&first, false, None);
    assert_eq!(second.stats.times_applied, 1.0);
    assert_eq!(second.stats.times_failed, 1.0);
    assert_eq!(second.stats.success_rate, 0.5);
}

#[test]
fn should_weight_updates_by_verdict_score_when_provided() {
    let strong = update(&base(), true, Some(1.0));
    let weak = update(&base(), true, Some(0.5));
    assert!(strong.confidence > weak.confidence);
}

#[test]
fn beta_1_1_prior_with_clean_success_verdict_score_0_9_produces_correct_alpha_beta_confidence() {
    posterior(&update(&base(), true, Some(0.9)), 1.9, 1.1, 1.9 / 3.0);
}

#[test]
fn beta_1_1_prior_with_hard_failure_verdict_score_0_2_produces_correct_alpha_beta_confidence() {
    posterior(&update(&base(), false, Some(0.2)), 1.2, 1.8, 1.2 / 3.0);
}

#[test]
fn beta_10_2_with_clean_success_produces_correct_alpha_beta_confidence() {
    let mut instinct = base();
    instinct.bayesian_alpha = Some(10.0);
    instinct.bayesian_beta = Some(2.0);
    instinct.confidence = 10.0 / 12.0;
    posterior(&update(&instinct, true, Some(0.9)), 10.9, 2.1, 10.9 / 13.0);
}

#[test]
fn returns_instinct_with_updated_bayesian_alpha_and_bayesian_beta_fields() {
    let updated = update(&base(), true, None);
    assert!(updated.bayesian_alpha.is_some());
    assert!(updated.bayesian_beta.is_some());
}

#[test]
fn permanent_instinct_returns_unchanged_frozen_confidence() {
    let mut permanent = base();
    permanent.status = InstinctStatus::Permanent;
    permanent.confidence = 0.96;
    permanent.bayesian_alpha = Some(25.0);
    permanent.bayesian_beta = Some(2.0);
    let updated = update(&permanent, true, Some(0.9));
    assert_eq!(updated, permanent);
    assert_eq!(updated.confidence, 0.96);
    assert_eq!(updated.bayesian_alpha, Some(25.0));
    assert_eq!(updated.bayesian_beta, Some(2.0));
}

#[test]
fn derives_alpha_beta_from_stats_when_not_stored_on_instinct() {
    let mut instinct = base();
    instinct.stats.times_suggested = 10.0;
    instinct.stats.times_applied = 5.0;
    instinct.stats.times_failed = 2.0;
    instinct.stats.success_rate = 0.71;
    let updated = update(&instinct, true, Some(0.9));
    close(updated.bayesian_alpha.unwrap(), 6.9);
    close(updated.bayesian_beta.unwrap(), 3.1);
}

#[test]
fn no_temporal_discount_applied_pure_posterior_only() {
    let mut instinct = base();
    instinct.bayesian_alpha = Some(2.0);
    instinct.bayesian_beta = Some(1.0);
    instinct.confidence = 2.0 / 3.0;
    instinct.stats.times_suggested = 3.0;
    instinct.stats.times_applied = 1.0;
    instinct.stats.success_rate = 1.0;
    close(update(&instinct, true, Some(0.9)).confidence, 2.9 / 4.0);
}

#[test]
fn no_blend_factor_applied_posterior_mean_is_the_confidence() {
    close(update(&base(), true, Some(1.0)).confidence, 2.0 / 3.0);
}

#[test]
fn initial_beta_1_1_produces_mean_0_5_matching_max_initial() {
    assert_eq!(base().confidence, 0.5);
    close(update(&base(), true, Some(0.5)).confidence, 0.5);
}

#[test]
fn should_return_intervention_tier_based_on_confidence() {
    use InterventionTier::{Auto, Passive, Suggest, Warn};
    for (confidence, tier) in [
        (0.9, Auto),
        (0.81, Auto),
        (0.8, Warn),
        (0.6, Warn),
        (0.5, Suggest),
        (0.3, Suggest),
        (0.29, Passive),
        (0.0, Passive),
    ] {
        assert_eq!(get_intervention_tier(confidence), tier, "{confidence}");
    }
}

#[test]
fn should_handle_exact_boundary_values_deterministically() {
    use InterventionTier::{Auto, Passive, Suggest, Warn};
    for (confidence, tier) in [
        (0.800001, Auto),
        (0.8, Warn),
        (0.6, Warn),
        (0.599, Suggest),
        (0.3, Suggest),
        (0.299, Passive),
    ] {
        assert_eq!(get_intervention_tier(confidence), tier, "{confidence}");
    }
}

fn verdict(success: bool, retries: Option<f64>, score: f64) {
    assert_eq!(
        get_verdict_score(success, retries),
        VerdictScore {
            success,
            verdict_score: score
        }
    );
}

#[test]
fn should_return_0_9_for_clean_success_retry_count_0_or_undefined() {
    verdict(true, None, 0.9);
    verdict(true, Some(0.0), 0.9);
}

#[test]
fn should_return_0_6_for_retry_success_retry_count_0() {
    verdict(true, Some(2.0), 0.6);
}

#[test]
fn should_return_0_2_for_hard_failure() {
    verdict(false, None, 0.2);
    verdict(false, Some(3.0), 0.2);
}
