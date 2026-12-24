//! `src/common/cost-model.test.ts`. Each test runs on a thread of its own, with module state of
//! its own.

#![allow(clippy::unwrap_used)]

use sb_values::common::cost_model::{
    ModelRates, delete_provider_cost, get_unpriced_providers_seen, is_free_seat,
    mark_provider_flat_fee, resolve_cost_rates, set_provider_cost,
};

/// `estimateCost`, which only tests use.
fn estimate_cost(input: f64, output: f64, provider: &str, model: Option<&str>) -> f64 {
    let rates = resolve_cost_rates(provider, model);
    (input * rates.input + output * rates.output) / 1_000_000.0
}

#[test]
fn calls_a_model_whose_id_ends_in_free_free_on_any_provider() {
    assert!(is_free_seat("opencode", Some("alpha-coder-free")));
    assert!(is_free_seat("opencode3", Some("Beta-Chat-FREE")));
    assert!(is_free_seat("openrouter", Some("vendor/model:free")));
}

#[test]
fn calls_a_priced_model_on_a_priced_provider_paid() {
    assert!(!is_free_seat("opencode2", Some("gamma-pro")));
    assert!(!is_free_seat("claude", Some("claude-sonnet-4-6")));
    assert!(!is_free_seat("opencode", Some("free-but-not-a-suffix")));
}

#[test]
fn calls_a_provider_whose_table_rate_is_0_free_as_the_ledger_prices_it() {
    assert!(is_free_seat("ollama", Some("llama3.3")));
    assert_eq!(
        estimate_cost(1_000.0, 1_000.0, "ollama", Some("llama3.3")),
        0.0
    );
}

#[test]
fn follows_a_provider_marked_flat_fee_at_bootstrap() {
    let name = "flat-fee-seat-under-test";
    set_provider_cost(
        name,
        ModelRates {
            input: 1.0,
            output: 2.0,
        },
    );
    assert!(!is_free_seat(name, None));
    mark_provider_flat_fee(name);
    assert!(is_free_seat(name, None));
    delete_provider_cost(name);
}

#[test]
fn never_calls_an_unpriced_provider_free_and_asking_neither_warns_nor_reports_it_as_spent() {
    let temp = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("warn", &format!("{}/cost.log", temp.path())).unwrap();
    assert!(!is_free_seat("provider-nobody-priced", Some("some-model")));
    assert_eq!(sb_log::get_log_ring_buffer(), []);
    assert!(!get_unpriced_providers_seen().contains(&"provider-nobody-priced".to_owned()));
}
