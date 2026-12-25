//! `agent-core/runner/budget-usage.test.ts`: `toBudgetUsage`, which lives in `budget-scope`.
#![allow(clippy::unwrap_used)]

use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_kernel::agent_core::control::budget_scope::to_budget_usage;
use sb_values::common::cost_model::{
    CacheableTokenUsage, estimate_cost_with_cache, resolve_cost_rates,
};

fn usage(input_tokens: f64, output_tokens: f64, cache_read: Option<f64>) -> TokenUsage {
    TokenUsage {
        input_tokens,
        output_tokens,
        total_tokens: input_tokens + output_tokens,
        cache_read_input_tokens: cache_read,
        cache_creation_input_tokens: None,
        cache_read_field: None,
    }
}

fn cost(usage: &TokenUsage, provider: &str, model: &str) -> f64 {
    to_budget_usage(Some(usage), provider, Some(model))
        .cost_usd
        .unwrap()
}

#[track_caller]
fn near(actual: f64, expected: f64, digits: i32) {
    assert!(
        (actual - expected).abs() < 10f64.powi(-digits) / 2.0,
        "{actual} is not close to {expected}"
    );
}

#[test]
fn a_million_cache_read_tokens_cost_a_tenth_of_a_million_plain_ones() {
    let rates = resolve_cost_rates("claude", None);
    assert!(rates.input > 0.0);
    let plain = cost(
        &usage(1_000_000.0, 0.0, None),
        "claude",
        "claude-sonnet-5",
    );
    let cached = cost(
        &usage(1_000_000.0, 0.0, Some(1_000_000.0)),
        "claude",
        "claude-sonnet-5",
    );
    near(plain, rates.input, 6);
    near(cached, rates.input * 0.1, 6);
    let ledger = estimate_cost_with_cache(
        &CacheableTokenUsage {
            input_tokens: 1_000_000.0,
            output_tokens: 0.0,
            cache_read_input_tokens: Some(1_000_000.0),
            model: Some("claude-sonnet-5".to_owned()),
            ..Default::default()
        },
        "claude",
    );
    near(cached, ledger, 9);
}

#[test]
fn a_free_tier_model_prices_at_zero_and_a_plain_prompt_is_unchanged() {
    assert_eq!(
        cost(&usage(5000.0, 100.0, None), "opencode", "some-model:free"),
        0.0
    );
    let rates = resolve_cost_rates("claude", None);
    let plain = cost(&usage(1000.0, 1000.0, None), "claude", "claude-sonnet-5");
    near(
        plain,
        (1000.0 * rates.input + 1000.0 * rates.output) / 1_000_000.0,
        9,
    );
}
