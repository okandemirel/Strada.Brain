//! `src/budget/cost-model.test.ts`, on `sb_budget::budget::cost_model`. Each test runs on a
//! thread of its own, with module state of its own.

#![allow(clippy::unwrap_used)]

mod common;

use common::{close_to, logs};
use sb_budget::budget::cost_model::{
    CacheableTokenUsage, CostRateSource, DEFAULT_COST, estimate_cost_with_cache,
    get_unpriced_providers_seen, provider_costs, resolve_cost_rates,
};

/// `estimateCost`: left out of the crates (only tests use it).
fn estimate_cost(input: f64, output: f64, provider: &str) -> f64 {
    let rates = resolve_cost_rates(provider, None);
    (input * rates.input + output * rates.output) / 1_000_000.0
}

/// `getProviderCosts`, left out likewise: (input, output).
fn get_provider_costs(provider: &str) -> (f64, f64) {
    let rates = resolve_cost_rates(provider, None);
    (rates.input, rates.output)
}

fn tokens(input: f64, output: f64) -> CacheableTokenUsage {
    CacheableTokenUsage {
        input_tokens: input,
        output_tokens: output,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
        model: None,
    }
}

#[test]
fn computes_claude_cost_correctly() {
    close_to(estimate_cost(1000.0, 500.0, "claude"), 0.0105, 2);
}

#[test]
fn returns_0_for_ollama_free() {
    assert_eq!(estimate_cost(1000.0, 500.0, "ollama"), 0.0);
}

#[test]
fn uses_default_cost_for_unknown_providers() {
    close_to(estimate_cost(1000.0, 500.0, "unknown-provider"), 0.007, 2);
}

#[test]
fn returns_deepseek_rates() {
    assert_eq!(get_provider_costs("deepseek"), (0.14, 0.28));
}

#[test]
fn returns_default_rates_for_nonexistent_provider() {
    assert_eq!(
        get_provider_costs("nonexistent"),
        (DEFAULT_COST.input, DEFAULT_COST.output)
    );
}

#[test]
fn matches_flat_pricing_when_no_cache_tokens_are_reported() {
    close_to(
        estimate_cost_with_cache(&tokens(1000.0, 500.0), "claude"),
        estimate_cost(1000.0, 500.0, "claude"),
        2,
    );
}

#[test]
fn bills_anthropic_cache_reads_at_0_1x_and_writes_at_1_25x_of_input() {
    let (input, output) = (3.0, 15.0);
    let expected =
        (800.0 * input + 100.0 * input * 1.25 + 100.0 * input * 0.1 + 200.0 * output) / 1_000_000.0;
    let usage = CacheableTokenUsage {
        cache_creation_input_tokens: Some(100.0),
        cache_read_input_tokens: Some(100.0),
        ..tokens(1000.0, 200.0)
    };
    close_to(estimate_cost_with_cache(&usage, "claude"), expected, 2);
}

#[test]
fn understates_nothing_when_cache_fields_exceed_reported_input_defensive_clamp() {
    let usage = CacheableTokenUsage {
        cache_read_input_tokens: Some(500.0),
        ..tokens(50.0, 0.0)
    };
    assert!(estimate_cost_with_cache(&usage, "claude") >= 0.0);
}

#[test]
fn degrades_to_uniform_input_pricing_for_providers_without_cache_economics() {
    let usage = CacheableTokenUsage {
        cache_read_input_tokens: Some(400.0),
        ..tokens(1000.0, 200.0)
    };
    close_to(
        estimate_cost_with_cache(&usage, "deepseek"),
        estimate_cost(1000.0, 200.0, "deepseek"),
        2,
    );
}

/// The names of `PROVIDER_PRESETS` (provider-registry.ts, a later unit), copied.
const PROVIDER_PRESET_NAMES: [&str; 14] = [
    "openai",
    "deepseek",
    "qwen",
    "kimi",
    "minimax",
    "groq",
    "mistral",
    "together",
    "fireworks",
    "gemini",
    "opencode",
    "opencode2",
    "opencode3",
    "openrouter",
];

#[test]
fn has_a_table_entry_for_every_provider_presets_name_plus_claude() {
    let table = provider_costs();
    let unpriced: Vec<&str> = PROVIDER_PRESET_NAMES
        .into_iter()
        .chain(["claude"])
        .filter(|name| !table.iter().any(|(known, _)| known == name))
        .collect();
    assert_eq!(unpriced, Vec::<&str>::new());
}

#[test]
fn prices_a_model_whose_id_declares_itself_free_at_0_whatever_the_provider_table_says() {
    let usage = CacheableTokenUsage {
        model: Some("nemotron-3.5-lightning-free".to_owned()),
        ..tokens(3_000_000.0, 10_000.0)
    };
    assert_eq!(estimate_cost_with_cache(&usage, "opencode2"), 0.0);
    assert_eq!(
        resolve_cost_rates("opencode2", Some("nemotron-3.5-lightning-free")).source,
        CostRateSource::FreeModel
    );
    assert_eq!(
        resolve_cost_rates("openrouter", Some("meta-llama/llama-3.3-70b-instruct:free")).source,
        CostRateSource::FreeModel
    );
    let paid = CacheableTokenUsage {
        model: Some("qwen3.6-plus".to_owned()),
        ..tokens(1_000_000.0, 0.0)
    };
    close_to(estimate_cost_with_cache(&paid, "opencode2"), 0.6, 2);
}

#[test]
fn names_the_fallback_an_unknown_providers_rates_carry_source_fallback_warn_once_and_are_listed() {
    logs::init();
    let first = resolve_cost_rates("brand-new-provider", Some("some-model"));
    assert_eq!(first.source, CostRateSource::Fallback);
    assert_eq!(first.input, DEFAULT_COST.input);
    assert_eq!(first.output, DEFAULT_COST.output);
    resolve_cost_rates("brand-new-provider", None);
    let warned = logs::metas_where(
        "Unpriced provider — spend is being estimated at the fallback rate, not measured",
        "provider",
        "brand-new-provider",
    );
    assert_eq!(warned.len(), 1);
    assert!(get_unpriced_providers_seen().contains(&"brand-new-provider".to_owned()));
    assert_eq!(
        resolve_cost_rates("claude", None).source,
        CostRateSource::Table
    );
}
