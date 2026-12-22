//! `src/config/presets.test.ts`, one test for each of its tests. The per preset titles
//! (`describe.each`) are one test each, over the five presets.

use sb_config::presets::{
    PROVIDER_MODEL_OPTIONS, Price, SYSTEM_PRESETS, SystemPreset, get_preset, get_provider_models,
    list_presets,
};

const ALL_PRESET_NAMES: [&str; 5] = ["free", "budget", "balanced", "performance", "premium"];

fn preset(name: &str) -> &'static SystemPreset {
    match get_preset(name) {
        Some(found) => found,
        None => panic!("no preset {name}"),
    }
}

fn each(check: impl Fn(&'static SystemPreset)) {
    for name in ALL_PRESET_NAMES {
        check(preset(name));
    }
}

fn tiers(p: &SystemPreset) -> [&'static str; 4] {
    [
        p.delegation_tier_local,
        p.delegation_tier_cheap,
        p.delegation_tier_standard,
        p.delegation_tier_premium,
    ]
}

fn has_model(p: &SystemPreset, provider: &str) -> bool {
    p.provider_models.iter().any(|(name, _)| *name == provider)
}

fn priced(price: &Price) {
    assert!(price.input >= 0.0 && price.output >= 0.0 && !price.model.is_empty());
}

#[test]
fn contains_exactly_5_presets() {
    assert_eq!(SYSTEM_PRESETS.len(), 5);
}

#[test]
fn contains_all_expected_preset_names() {
    for name in ALL_PRESET_NAMES {
        assert!(SYSTEM_PRESETS.iter().any(|p| p.name == name), "{name}");
    }
}

#[test]
fn each_preset_name_matches_its_key_in_the_record() {
    for p in SYSTEM_PRESETS {
        assert!(get_preset(p.name).is_some_and(|found| std::ptr::eq(found, p)));
    }
}

#[test]
fn has_a_non_empty_label() {
    each(|p| assert!(!p.label.is_empty()));
}

#[test]
fn has_a_non_empty_description() {
    each(|p| assert!(!p.description.is_empty()));
}

#[test]
fn has_a_non_empty_estimated_monthly_cost() {
    each(|p| assert!(p.estimated_monthly_cost.starts_with('$')));
}

#[test]
fn has_a_non_empty_provider_chain() {
    each(|p| assert!(!p.provider_chain.is_empty()));
}

#[test]
fn has_at_least_one_entry_in_provider_models() {
    each(|p| assert!(!p.provider_models.is_empty()));
}

#[test]
fn has_all_four_delegation_tiers_defined() {
    each(|p| assert!(tiers(p).iter().all(|t| !t.is_empty())));
}

#[test]
fn delegation_tiers_follow_provider_model_format() {
    each(|p| {
        for tier in tiers(p) {
            let (provider, model) = tier.split_once(':').unwrap_or_default();
            assert!(
                !provider.is_empty() && provider.bytes().all(|b| b.is_ascii_lowercase()),
                "{tier}"
            );
            assert!(!model.is_empty(), "{tier}");
        }
    });
}

#[test]
fn has_embedding_provider_and_embedding_model() {
    each(|p| assert!(!p.embedding_provider.is_empty() && !p.embedding_model.is_empty()));
}

#[test]
fn has_complete_pricing_chat_object() {
    each(|p| priced(&p.chat_price));
}

#[test]
fn has_complete_pricing_embedding_object() {
    each(|p| {
        let (per_million, model) = p.embedding_price;
        assert!(per_million >= 0.0 && !model.is_empty());
    });
}

#[test]
fn has_complete_pricing_delegation_cheap_object() {
    each(|p| priced(&p.cheap_price));
}

#[test]
fn has_complete_pricing_delegation_premium_object() {
    each(|p| priced(&p.premium_price));
}

#[test]
fn chat_input_pricing_is_non_decreasing_across_presets() {
    let prices: Vec<f64> = ALL_PRESET_NAMES
        .iter()
        .map(|n| preset(n).chat_price.input)
        .collect();
    assert!(
        prices.windows(2).all(|pair| pair[1] >= pair[0]),
        "{prices:?}"
    );
}

#[test]
fn chat_output_pricing_is_non_decreasing_across_presets() {
    let prices: Vec<f64> = ALL_PRESET_NAMES
        .iter()
        .map(|n| preset(n).chat_price.output)
        .collect();
    assert!(
        prices.windows(2).all(|pair| pair[1] >= pair[0]),
        "{prices:?}"
    );
}

#[test]
fn free_preset_has_zero_cost_for_all_pricing_fields() {
    let free = preset("free");
    for price in [&free.chat_price, &free.cheap_price, &free.premium_price] {
        assert_eq!((price.input, price.output), (0.0, 0.0));
    }
    assert_eq!(free.embedding_price.0, 0.0);
}

#[test]
fn non_free_presets_have_at_least_one_non_zero_pricing_field() {
    for name in ALL_PRESET_NAMES.iter().filter(|n| **n != "free") {
        let p = preset(name);
        let amounts = [
            p.chat_price.input,
            p.chat_price.output,
            p.embedding_price.0,
            p.cheap_price.input,
            p.premium_price.input,
        ];
        assert!(amounts.iter().any(|a| *a > 0.0), "{name}");
    }
}

#[test]
fn uses_only_ollama_provider() {
    let free = preset("free");
    assert_eq!(free.provider_chain, "ollama");
    let providers: Vec<&str> = free.provider_models.iter().map(|(p, _)| *p).collect();
    assert_eq!(providers, ["ollama"]);
}

#[test]
fn uses_ollama_for_embedding() {
    assert_eq!(preset("free").embedding_provider, "ollama");
}

#[test]
fn has_0_estimated_monthly_cost() {
    assert_eq!(preset("free").estimated_monthly_cost, "$0");
}

#[test]
fn returns_the_correct_preset_for() {
    for name in ALL_PRESET_NAMES {
        assert_eq!(preset(name).name, name);
    }
}

#[test]
fn returns_undefined_for_an_unknown_preset_name() {
    assert!(get_preset("nonexistent").is_none());
}

#[test]
fn returns_undefined_for_an_empty_string() {
    assert!(get_preset("").is_none());
}

#[test]
fn is_case_sensitive() {
    for name in ["FREE", "Budget", "BALANCED"] {
        assert!(get_preset(name).is_none(), "{name}");
    }
}

#[test]
fn returns_undefined_for_whitespace_padded_names() {
    assert!(get_preset(" free").is_none());
    assert!(get_preset("free ").is_none());
}

#[test]
fn returns_undefined_for_the_prototype_key() {
    for name in ["constructor", "toString", "hasOwnProperty", "__proto__"] {
        assert!(get_preset(name).is_none(), "{name}");
    }
}

#[test]
fn returns_exactly_5_entries() {
    assert_eq!(list_presets().len(), 5);
}

#[test]
fn returns_entries_with_name_label_cost_and_description() {
    for entry in list_presets() {
        assert!(!entry.name.is_empty() && !entry.label.is_empty());
        assert!(!entry.cost.is_empty() && !entry.description.is_empty());
    }
}

#[test]
fn contains_all_preset_names() {
    let names: Vec<&str> = list_presets().iter().map(|e| e.name).collect();
    for expected in ALL_PRESET_NAMES {
        assert!(names.contains(&expected), "{expected}");
    }
}

#[test]
fn cost_field_matches_estimated_monthly_cost_from_system_presets() {
    for entry in list_presets() {
        assert_eq!(entry.cost, preset(entry.name).estimated_monthly_cost);
    }
}

#[test]
fn returns_a_new_array_on_each_call() {
    let (a, b) = (list_presets(), list_presets());
    assert_ne!(a.as_ptr(), b.as_ptr());
    let values = |list: &[sb_config::presets::PresetSummary]| -> Vec<_> {
        list.iter().map(|p| p.to_value()).collect()
    };
    assert_eq!(values(&a), values(&b));
}

#[test]
fn contains_entries_for_multiple_providers() {
    assert!(PROVIDER_MODEL_OPTIONS.len() >= 5);
}

#[test]
fn each_provider_has_at_least_one_model_option() {
    for (provider, options) in PROVIDER_MODEL_OPTIONS {
        assert!(!options.is_empty(), "{provider}");
    }
}

#[test]
fn every_model_option_has_required_fields_with_valid_types() {
    for opt in PROVIDER_MODEL_OPTIONS.iter().flat_map(|(_, o)| o.iter()) {
        assert!(!opt.model.is_empty() && !opt.label.is_empty());
        assert!(["budget", "standard", "premium"].contains(&opt.tier));
        assert!(opt.input_per_1m >= 0.0 && opt.output_per_1m >= 0.0);
        assert!(!opt.context_window.is_empty());
    }
}

#[test]
fn output_pricing_is_greater_than_or_equal_to_input_pricing_for_each_model() {
    for opt in PROVIDER_MODEL_OPTIONS.iter().flat_map(|(_, o)| o.iter()) {
        assert!(opt.output_per_1m >= opt.input_per_1m, "{}", opt.model);
    }
}

#[test]
fn returns_models_for_a_known_provider() {
    let claude = get_provider_models("claude");
    assert!(claude.first().is_some_and(|m| !m.model.is_empty()));
}

#[test]
fn returns_the_same_array_reference_as_provider_model_options_for_a_known_provider() {
    let own = PROVIDER_MODEL_OPTIONS.iter().find(|(p, _)| *p == "openai");
    assert!(own.is_some_and(|(_, o)| std::ptr::eq(*o, get_provider_models("openai"))));
}

#[test]
fn returns_an_empty_array_for_an_unknown_provider() {
    assert!(get_provider_models("nonexistent-provider").is_empty());
    assert!(get_provider_models("").is_empty());
}

#[test]
fn returns_non_empty_array_for_provider() {
    for (provider, _) in PROVIDER_MODEL_OPTIONS {
        assert!(!get_provider_models(provider).is_empty(), "{provider}");
    }
}

#[test]
fn every_provider_in_provider_chain_has_a_corresponding_entry_in_provider_models() {
    for p in SYSTEM_PRESETS {
        for provider in p.provider_chain.split(',') {
            assert!(has_model(p, provider), "{}: {provider}", p.name);
        }
    }
}

#[test]
fn delegation_tiers_reference_providers_that_are_available() {
    for p in SYSTEM_PRESETS {
        for tier in tiers(p) {
            let provider = tier.split(':').next().unwrap_or_default();
            assert!(has_model(p, provider) || provider == "ollama", "{tier}");
        }
    }
}

#[test]
fn embedding_base_url_is_only_set_when_embedding_provider_is_gemini() {
    for p in SYSTEM_PRESETS {
        if p.embedding_base_url.is_some() {
            assert_eq!(p.embedding_provider, "gemini");
        }
    }
}
