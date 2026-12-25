//! `src/budget/budget-types.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use common::close_to;
use sb_budget::budget::budget_types::{
    DEFAULT_BUDGET_CONFIG, NO_BUDGET_LIMIT, has_budget_limit, to_budget_usage,
};

#[test]
fn computes_pct_correctly_3_5_10_0_35() {
    let usage = to_budget_usage(3.5, 10.0);
    assert_eq!(usage.used_usd, 3.5);
    assert_eq!(usage.limit_usd, 10.0);
    close_to(usage.pct, 0.35, 2);
}

#[test]
fn a_limit_of_zero_with_spend_is_fully_spent_no_limit_has_no_share_plan_2_1b() {
    let usage = to_budget_usage(5.0, 0.0);
    assert_eq!(usage.pct, 1.0);
    assert_eq!(usage.used_usd, 5.0);
    assert_eq!(usage.limit_usd, 0.0);
    assert_eq!(to_budget_usage(0.0, 0.0).pct, 0.0);
    assert_eq!(to_budget_usage(5.0, NO_BUDGET_LIMIT).pct, 0.0);
}

#[test]
fn handles_over_budget_15_10_1_5() {
    close_to(to_budget_usage(15.0, 10.0).pct, 1.5, 2);
}

#[test]
fn has_no_daily_limit_by_default_plan_2_1b_1_not_0() {
    assert_eq!(DEFAULT_BUDGET_CONFIG.daily_limit_usd, NO_BUDGET_LIMIT);
    assert!(!has_budget_limit(DEFAULT_BUDGET_CONFIG.daily_limit_usd));
}

#[test]
fn has_no_monthly_limit_by_default_and_zero_is_a_limit() {
    assert_eq!(DEFAULT_BUDGET_CONFIG.monthly_limit_usd, NO_BUDGET_LIMIT);
    assert!(has_budget_limit(0.0));
    assert!(has_budget_limit(2.5));
}

#[test]
fn has_agentdefaultusd_5_0() {
    assert_eq!(DEFAULT_BUDGET_CONFIG.sub_limits.agent_default_usd, 5.0);
}

#[test]
fn has_verificationpct_0_15() {
    assert_eq!(DEFAULT_BUDGET_CONFIG.sub_limits.verification_pct, 0.15);
}
