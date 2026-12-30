//! `agents/multi/delegation/tier-resolution.test.ts`.

#![allow(clippy::unwrap_used)]

use std::collections::HashSet;

use sb_contracts::agents::multi::delegation::delegation_types::ModelTier;
use sb_contracts::agents::multi::delegation::delegation_types::ModelTier::{
    Cheap, Local, Premium, Standard,
};
use sb_orchestrate::agents::multi::delegation::tier_resolution::{
    BehavioralScoreLookup, ResolveTierMapParams, ResolveTierMapResult, TIER_ORDER, TierDerivation,
    TierSource, resolve_tier_map,
};
use sb_providers::agents::multi::delegation::tier_resolution::parse_tier_spec;
use sb_providers::agents::providers::model_intelligence::ModelInfo;

fn model(id: &str, provider: &str) -> ModelInfo {
    ModelInfo {
        id: id.to_owned(),
        provider: provider.to_owned(),
        context_window: 200_000.0,
        max_output_tokens: 8_000.0,
        input_price_per_million: Some(1.0),
        output_price_per_million: Some(5.0),
        supports_vision: false,
        supports_thinking: false,
        supports_tool_calling: true,
        supports_streaming: true,
        last_updated: 0.0,
    }
}

/// `model` with its window, output ceiling and prices.
fn sized(id: &str, provider: &str, context: f64, output: f64, price: (f64, f64)) -> ModelInfo {
    ModelInfo {
        context_window: context,
        max_output_tokens: output,
        input_price_per_million: Some(price.0),
        output_price_per_million: Some(price.1),
        ..model(id, provider)
    }
}

/// Vision and thinking.
fn full(m: ModelInfo) -> ModelInfo {
    ModelInfo {
        supports_vision: true,
        supports_thinking: true,
        ..m
    }
}

fn thinking(m: ModelInfo) -> ModelInfo {
    ModelInfo {
        supports_thinking: true,
        ..m
    }
}

fn opus() -> ModelInfo {
    full(sized(
        "claude-opus-5",
        "claude",
        1_000_000.0,
        128_000.0,
        (5.0, 25.0),
    ))
}

fn sonnet() -> ModelInfo {
    full(sized(
        "claude-sonnet-5",
        "claude",
        1_000_000.0,
        128_000.0,
        (3.0, 15.0),
    ))
}

fn haiku() -> ModelInfo {
    full(sized(
        "claude-haiku-4-5",
        "claude",
        200_000.0,
        64_000.0,
        (1.0, 5.0),
    ))
}

fn llama() -> ModelInfo {
    sized("llama3.3", "ollama", 128_000.0, 8_000.0, (0.0, 0.0))
}

fn catalog() -> Vec<ModelInfo> {
    vec![opus(), sonnet(), haiku(), llama()]
}

const ALL_PROVIDERS: [&str; 2] = ["claude", "ollama"];

#[derive(Default)]
struct Ask<'a> {
    configured: &'a [(ModelTier, &'a str)],
    chain: &'a [&'a str],
    behavioral_score: Option<&'a BehavioralScoreLookup<'a>>,
}

fn resolve_with(ask: Ask<'_>, catalog: &[ModelInfo], available: &[&str]) -> ResolveTierMapResult {
    let configured: Vec<(ModelTier, String)> = ask
        .configured
        .iter()
        .map(|(tier, spec)| (*tier, (*spec).to_owned()))
        .collect();
    let available: Vec<String> = available.iter().map(|p| (*p).to_owned()).collect();
    let chain: Vec<String> = ask.chain.iter().map(|p| (*p).to_owned()).collect();
    resolve_tier_map(&ResolveTierMapParams {
        configured: &configured,
        catalog,
        available_providers: &available,
        chain: &chain,
        behavioral_score: ask.behavioral_score,
    })
}

fn resolve(catalog: &[ModelInfo], available: &[&str]) -> ResolveTierMapResult {
    resolve_with(Ask::default(), catalog, available)
}

fn pinned(
    configured: &[(ModelTier, &str)],
    catalog: &[ModelInfo],
    available: &[&str],
) -> ResolveTierMapResult {
    let ask = Ask {
        configured,
        ..Ask::default()
    };
    resolve_with(ask, catalog, available)
}

fn observed(
    score: &BehavioralScoreLookup<'_>,
    catalog: &[ModelInfo],
    available: &[&str],
) -> ResolveTierMapResult {
    let ask = Ask {
        behavioral_score: Some(score),
        ..Ask::default()
    };
    resolve_with(ask, catalog, available)
}

fn spec(r: &ResolveTierMapResult, tier: ModelTier) -> Option<&str> {
    r.tiers
        .iter()
        .find(|(t, _)| *t == tier)
        .map(|(_, s)| s.as_str())
}

fn derivation(r: &ResolveTierMapResult, tier: ModelTier) -> &TierDerivation {
    r.derivations.iter().find(|d| d.tier == tier).unwrap()
}

/// `Object.values(r.tiers).join(" ")`.
fn all_specs(r: &ResolveTierMapResult) -> String {
    r.tiers
        .iter()
        .map(|(_, s)| s.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

// ─── resolveTierMap — pins ───

#[test]
fn uses_an_operator_pin_verbatim_and_never_derives_over_it() {
    let r = pinned(
        &[(Premium, "claude:some-private-deployment")],
        &catalog(),
        &ALL_PROVIDERS,
    );
    assert_eq!(spec(&r, Premium), Some("claude:some-private-deployment"));
    assert_eq!(derivation(&r, Premium).source, TierSource::Pin);
}

#[test]
fn passes_an_unparseable_pin_through_rather_than_dropping_it() {
    let r = pinned(&[(Standard, "no-colon-here")], &catalog(), &ALL_PROVIDERS);
    assert_eq!(spec(&r, Standard), Some("no-colon-here"));
    assert!(derivation(&r, Standard).reason.contains("unparseable"));
}

#[test]
fn treats_whitespace_only_config_as_empty_and_derives() {
    let r = pinned(&[(Standard, "   ")], &catalog(), &ALL_PROVIDERS);
    assert_eq!(derivation(&r, Standard).source, TierSource::Derived);
}

// ─── resolveTierMap — derivation ───

#[test]
fn derives_only_from_the_runs_chain_when_one_is_declared() {
    let ask = Ask {
        configured: &[(Cheap, ""), (Standard, ""), (Premium, ""), (Local, "")],
        chain: &["ollama"],
        ..Ask::default()
    };
    let r = resolve_with(ask, &catalog(), &ALL_PROVIDERS);
    let specs: Vec<&str> = r
        .tiers
        .iter()
        .map(|(_, s)| s.as_str())
        .filter(|s| !s.is_empty())
        .collect();
    assert!(!specs.is_empty());
    for s in specs {
        assert!(s.starts_with("ollama:"), "{s}");
    }
    assert!(
        r.derivations
            .iter()
            .any(|d| d.source == TierSource::Derived)
    );
}

#[test]
fn derives_every_tier_when_nothing_is_configured() {
    let r = resolve(&catalog(), &ALL_PROVIDERS);
    for tier in TIER_ORDER {
        assert!(
            spec(&r, tier).is_some_and(|s| !s.is_empty()),
            "tier {tier:?}"
        );
    }
}

#[test]
fn picks_the_most_capable_model_for_premium_regardless_of_price() {
    let r = resolve(&catalog(), &ALL_PROVIDERS);
    assert!(
        ["claude:claude-opus-5", "claude:claude-sonnet-5"].contains(&spec(&r, Premium).unwrap())
    );
}

#[test]
fn picks_a_cheaper_model_for_cheap_than_for_premium() {
    let r = resolve(&catalog(), &ALL_PROVIDERS);
    assert_eq!(spec(&r, Cheap), Some("claude:claude-haiku-4-5"));
    assert_ne!(spec(&r, Cheap), spec(&r, Premium));
}

#[test]
fn routes_local_to_a_zero_cost_local_provider() {
    let r = resolve(&catalog(), &ALL_PROVIDERS);
    assert_eq!(spec(&r, Local), Some("ollama:llama3.3"));
}

#[test]
fn never_puts_a_local_model_in_a_paid_tier() {
    let r = resolve(&catalog(), &ALL_PROVIDERS);
    for tier in [Cheap, Standard, Premium] {
        assert!(
            !spec(&r, tier).unwrap().contains("ollama:"),
            "tier {tier:?}"
        );
    }
}

// ─── resolveTierMap — availability ───

#[test]
fn ignores_models_whose_provider_has_no_credential() {
    let r = resolve(&catalog(), &["ollama"]);
    assert_eq!(spec(&r, Local), Some("ollama:llama3.3"));
    assert_eq!(spec(&r, Premium), None);
    assert_eq!(derivation(&r, Premium).source, TierSource::Unresolved);
}

#[test]
fn reports_unresolved_rather_than_inventing_a_fallback_on_an_empty_catalog() {
    let r = resolve(&[], &ALL_PROVIDERS);
    assert!(r.tiers.is_empty());
    assert!(
        r.derivations
            .iter()
            .all(|d| d.source == TierSource::Unresolved)
    );
}

#[test]
fn still_honors_a_pin_for_a_provider_with_no_credential() {
    let r = pinned(
        &[(Premium, "claude:claude-opus-5")],
        &catalog(),
        &["ollama"],
    );
    assert_eq!(spec(&r, Premium), Some("claude:claude-opus-5"));
}

// ─── resolveTierMap — excludes non-tool models ───

#[test]
fn never_selects_a_model_that_cannot_call_tools() {
    let no_tools = ModelInfo {
        supports_tool_calling: false,
        ..sized("text-only", "claude", 1_000_000.0, 128_000.0, (0.01, 0.01))
    };
    let r = resolve(&[no_tools, haiku()], &["claude"]);
    for tier in TIER_ORDER {
        assert!(!spec(&r, tier).unwrap_or("").contains("text-only"));
    }
}

// ─── resolveTierMap — observed behavior ───

#[test]
fn lets_a_strong_observation_promote_an_otherwise_equal_model() {
    let windowed = |id| ModelInfo {
        context_window: 500_000.0,
        ..model(id, "claude")
    };
    let pair = [windowed("a"), windowed("b")];
    let base = resolve(&pair, &["claude"]);
    assert_eq!(spec(&base, Cheap), Some("claude:a"));

    let score = |_: &str, id: &str| Some(if id == "b" { 1.0 } else { 0.0 });
    let with_observation = observed(&score, &pair, &["claude"]);
    assert_eq!(spec(&with_observation, Cheap), Some("claude:b"));
}

#[test]
fn does_not_let_observation_alone_override_a_large_capability_gap_at_premium() {
    let score = |_: &str, id: &str| Some(if id == "claude-haiku-4-5" { 1.0 } else { 0.0 });
    let r = observed(&score, &catalog(), &ALL_PROVIDERS);
    assert_ne!(spec(&r, Premium), Some("claude:claude-haiku-4-5"));
}

#[test]
fn observation_is_load_bearing_for_the_cost_sensitive_tiers() {
    let without = resolve(&catalog(), &ALL_PROVIDERS);
    let score = |_: &str, id: &str| Some(if id == "claude-opus-5" { 1.0 } else { 0.0 });
    let with = observed(&score, &catalog(), &ALL_PROVIDERS);
    assert_ne!(with.tiers, without.tiers);
    assert_eq!(spec(&with, Cheap), Some("claude:claude-opus-5"));
    assert_ne!(spec(&without, Cheap), Some("claude:claude-opus-5"));
}

#[test]
fn ignores_a_non_finite_observation_instead_of_poisoning_the_score() {
    let score = |_: &str, _: &str| Some(f64::NAN);
    let r = observed(&score, &catalog(), &ALL_PROVIDERS);
    assert!(spec(&r, Premium).is_some_and(|s| !s.is_empty()));
    assert_eq!(spec(&r, Cheap), Some("claude:claude-haiku-4-5"));
}

// ─── resolveTierMap — real-catalog hazards ───

#[test]
fn never_selects_an_account_specific_fine_tune() {
    let ft = sized(
        "ft:gpt-4.1-nano-2025-04-14",
        "openai",
        1_047_576.0,
        32_000.0,
        (0.2, 0.8),
    );
    let r = resolve(&[ft, sonnet()], &["openai", "claude"]);
    for tier in TIER_ORDER {
        assert!(!spec(&r, tier).unwrap_or("").contains("ft:"));
    }
}

#[test]
fn does_not_treat_an_ollama_cloud_tag_as_a_local_model() {
    let cloud = sized(
        "deepseek-v3.1:671b-cloud",
        "ollama",
        163_840.0,
        8_000.0,
        (0.0, 0.0),
    );
    let r = resolve(&[cloud, llama()], &["ollama"]);
    assert_eq!(spec(&r, Local), Some("ollama:llama3.3"));
}

#[test]
fn excludes_specialized_non_chat_endpoints() {
    let dr = thinking(sized(
        "o4-mini-deep-research",
        "openai",
        200_000.0,
        8_000.0,
        (2.0, 8.0),
    ));
    let r = resolve(&[dr, sonnet()], &["openai", "claude"]);
    assert!(!spec(&r, Premium).unwrap().contains("deep-research"));
}

#[test]
fn treats_a_dated_snapshot_and_its_alias_as_the_same_model() {
    let mini = |id| sized(id, "openai", 128_000.0, 8_000.0, (0.15, 0.6));
    let other = sized("gpt-4.1", "openai", 1_000_000.0, 32_000.0, (2.0, 8.0));
    let r = resolve(
        &[mini("gpt-4o-mini"), mini("gpt-4o-mini-2025-03-11"), other],
        &["openai"],
    );
    assert_ne!(spec(&r, Cheap), spec(&r, Standard));
    let both_are_same_family = spec(&r, Cheap).is_some_and(|s| s.contains("gpt-4o-mini"))
        && spec(&r, Standard).is_some_and(|s| s.contains("gpt-4o-mini"));
    assert!(!both_are_same_family);
}

#[test]
fn excludes_web_search_specialized_endpoints_but_keeps_ordinary_previews() {
    let searchy = sized(
        "gpt-4o-mini-search-preview",
        "openai",
        128_000.0,
        8_000.0,
        (0.15, 0.6),
    );
    let ordinary = sized(
        "gemini-3-flash-preview",
        "gemini",
        1_000_000.0,
        8_000.0,
        (0.5, 3.0),
    );
    let r = resolve(&[searchy, ordinary], &["openai", "gemini"]);
    let all = all_specs(&r);
    assert!(!all.contains("search-preview"));
    assert!(all.contains("gemini-3-flash-preview"));
}

#[test]
fn never_selects_the_non_chat_modality_model() {
    for id in [
        "gpt-4o-mini-audio-preview",
        "gpt-4o-realtime-preview",
        "gpt-4o-transcribe",
        "some-image-gen-model",
    ] {
        let modal = sized(id, "openai", 128_000.0, 8_000.0, (0.15, 0.6));
        let r = resolve(&[modal, sonnet()], &["openai", "claude"]);
        assert!(!all_specs(&r).contains(id), "{id}");
    }
}

#[test]
fn refuses_to_auto_derive_an_absurdly_expensive_model() {
    let legacy = thinking(sized(
        "o1-pro-2025-03-19",
        "openai",
        200_000.0,
        100_000.0,
        (150.0, 600.0),
    ));
    let frontier = thinking(sized(
        "gpt-5-pro",
        "openai",
        400_000.0,
        128_000.0,
        (15.0, 120.0),
    ));
    let r = resolve(&[legacy, frontier], &["openai"]);
    assert_eq!(spec(&r, Premium), Some("openai:gpt-5-pro"));
}

#[test]
fn still_honors_a_pin_above_the_auto_derivation_price_ceiling() {
    let r = pinned(&[(Premium, "openai:o1-pro-2025-03-19")], &[], &["openai"]);
    assert_eq!(spec(&r, Premium), Some("openai:o1-pro-2025-03-19"));
}

#[test]
fn gives_each_paid_tier_a_distinct_model_when_candidates_allow() {
    let r = resolve(&catalog(), &ALL_PROVIDERS);
    let paid = [spec(&r, Cheap), spec(&r, Standard), spec(&r, Premium)];
    assert_eq!(HashSet::from(paid).len(), paid.len());
}

#[test]
fn reuses_a_model_rather_than_leaving_a_tier_unresolved_when_it_is_the_only_option() {
    let r = resolve(&[model("solo", "claude")], &["claude"]);
    assert_eq!(spec(&r, Cheap), Some("claude:solo"));
    assert_eq!(spec(&r, Premium), Some("claude:solo"));
}

#[test]
fn prefers_a_pricier_model_for_premium_when_specs_are_comparable() {
    let nano = full(sized("nano", "openai", 1_000_000.0, 128_000.0, (0.1, 0.4)));
    let frontier = full(sized(
        "frontier",
        "openai",
        1_000_000.0,
        128_000.0,
        (5.0, 25.0),
    ));
    let r = resolve(&[nano, frontier], &["openai"]);
    assert_eq!(spec(&r, Premium), Some("openai:frontier"));
    assert_eq!(spec(&r, Cheap), Some("openai:nano"));
}

// ─── resolveTierMap — determinism & reporting ───

#[test]
fn is_deterministic_across_repeated_calls() {
    let once = resolve(&catalog(), &ALL_PROVIDERS);
    let twice = resolve(&catalog(), &ALL_PROVIDERS);
    assert_eq!(twice.tiers, once.tiers);
}

#[test]
fn reports_a_reason_for_every_tier_so_the_choice_is_auditable() {
    let r = pinned(
        &[(Premium, "claude:claude-opus-5")],
        &catalog(),
        &ALL_PROVIDERS,
    );
    assert_eq!(r.derivations.len(), TIER_ORDER.len());
    for d in &r.derivations {
        assert!(!d.reason.is_empty());
    }
}

// ─── parseTierSpec ───

#[test]
fn parses() {
    for (text, provider, model) in [
        ("claude:claude-opus-5", "claude", "claude-opus-5"),
        ("ollama:llama3.3", "ollama", "llama3.3"),
        ("opencode:opencode/gpt-5.5", "opencode", "opencode/gpt-5.5"),
    ] {
        let parsed = parse_tier_spec(text).unwrap();
        assert_eq!(
            (parsed.provider.as_str(), parsed.model.as_str()),
            (provider, model)
        );
    }
}

#[test]
fn rejects() {
    for text in ["", "nocolon", ":leading", "trailing:"] {
        assert_eq!(parse_tier_spec(text), None, "{text}");
    }
}

// ─── a model whose price is unknown ───

#[test]
fn is_not_auto_selected_for_any_tier_and_is_never_read_as_free() {
    let unpriced = ModelInfo {
        input_price_per_million: None,
        output_price_per_million: None,
        ..full(sized(
            "mystery-large",
            "openrouter",
            1_000_000.0,
            128_000.0,
            (0.0, 0.0),
        ))
    };
    let r = resolve(&[unpriced], &["openrouter"]);
    assert!(r.tiers.is_empty());
}
