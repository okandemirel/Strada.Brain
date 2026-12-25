//! `src/agents/providers/selection/model-shape.test.ts`. The providers, the registry's chain and
//! the service that reads the feeds are later units': capability cells stand for a provider and
//! an installed lookup for the loaded feeds. No request body is read.
#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::{
    ProviderCapabilities, ReasoningEffort,
};
use sb_js::json;
use sb_providers::agents::providers::selection::model_shape::*;

/// Providers are built before the lookup is installed, the order boot runs in.
fn cell() -> Rc<CapabilityCell> {
    Rc::new(CapabilityCell::new(ProviderCapabilities {
        max_tokens: 8_192.0,
        context_window: Some(128_000.0),
        vision: true,
        reasoning_effort: Some(ReasoningEffort::Low),
        ..ProviderCapabilities::default()
    }))
}

fn seed(model: &str) -> Option<ModelShapeFacts> {
    let efforts = |text: &str| Some(json::parse(text).unwrap());
    Some(match model {
        "seed-mini" => ModelShapeFacts {
            context_window: Some(64_000.0),
            max_output_tokens: Some(4_000.0),
            supports_vision: Some(false),
            reasoning_efforts: efforts(r#"["high"]"#),
            structured_output: Some(true),
            ..ModelShapeFacts::default()
        },
        "seed-huge" => ModelShapeFacts {
            context_window: Some(2_000_000.0),
            max_output_tokens: Some(500_000.0),
            supports_vision: Some(true),
            structured_output: Some(true),
            ..ModelShapeFacts::default()
        },
        "seed-claude-next" => ModelShapeFacts {
            context_window: Some(200_000.0),
            max_output_tokens: Some(64_000.0),
            ..ModelShapeFacts::default()
        },
        "seed-toggle" => ModelShapeFacts::default(),
        "claude-haiku-4-5" => ModelShapeFacts {
            max_output_tokens: Some(999_000.0),
            ..ModelShapeFacts::default()
        },
        "claude-opus-5" => ModelShapeFacts {
            max_output_tokens: Some(32_000.0),
            ..ModelShapeFacts::default()
        },
        _ => return None,
    })
}

fn boot() -> Remove {
    install_model_shape_lookup(Rc::new(|_, model| seed(model)))
}

fn built(model: &str, cap_from_facts: bool) -> Rc<CapabilityCell> {
    let provider = cell();
    overlay_model_shape(&provider, "opencode", model, cap_from_facts).unwrap();
    provider
}

#[test]
fn narrows_what_a_seat_sends_and_never_adds_a_field_from_a_feed_row() {
    let provider = built("seed-mini", false);
    let before = provider.read().unwrap();
    assert!(before.vision);
    assert_eq!(before.reasoning_effort, Some(ReasoningEffort::Low));
    let remove = boot();
    let after = provider.read().unwrap();
    assert_eq!(
        (after.max_tokens, after.context_window, after.vision),
        (4_000.0, Some(64_000.0), false)
    );
    assert_eq!(after.structured_output, None);
    assert_eq!(after.reasoning_effort, None);
    remove();
}

#[test]
fn raises_none_of_a_seats_measured_limits_and_leaves_an_unlisted_model_alone() {
    let (huge, unlisted) = (built("seed-huge", false), built("seed-nowhere", false));
    let declared = unlisted.read().unwrap();
    let remove = boot();
    assert_eq!(huge.read().unwrap(), declared);
    assert_eq!(unlisted.read().unwrap(), declared);
    remove();
}

#[test]
fn gives_a_model_with_a_guessed_cap_its_stated_output_cap() {
    let provider = Rc::new(CapabilityCell::new(ProviderCapabilities {
        max_tokens: 8_192.0,
        context_window: Some(200_000.0),
        ..ProviderCapabilities::default()
    }));
    overlay_model_shape(&provider, "claude", "seed-claude-next", true).unwrap();
    assert_eq!(provider.read().unwrap().max_tokens, 8_192.0);
    let remove = boot();
    let after = provider.read().unwrap();
    assert_eq!(
        (after.max_tokens, after.context_window),
        (64_000.0, Some(200_000.0))
    );
    remove();
}

#[test]
fn keeps_the_effort_a_seat_sends_when_the_listing_names_no_effort_values() {
    let provider = built("seed-toggle", false);
    let remove = boot();
    assert_eq!(
        provider.read().unwrap().reasoning_effort,
        Some(ReasoningEffort::Low)
    );
    remove();
}

#[test]
fn only_lowers_a_catalogued_cap() {
    let catalogued = |model: &str| {
        let provider = Rc::new(CapabilityCell::new(ProviderCapabilities {
            max_tokens: 64_000.0,
            ..ProviderCapabilities::default()
        }));
        overlay_model_shape(&provider, "claude", model, false).unwrap();
        provider
    };
    let (haiku, opus) = (catalogued("claude-haiku-4-5"), catalogued("claude-opus-5"));
    let remove = boot();
    assert_eq!(haiku.read().unwrap().max_tokens, 64_000.0);
    assert_eq!(opus.read().unwrap().max_tokens, 32_000.0);
    remove();
}

#[test]
fn a_chain_built_before_the_feeds_reports_its_members_narrowed_limits() {
    let member = built("seed-mini", false);
    let chain = Rc::new(CapabilityCell::new(member.read().unwrap()));
    chain_capabilities(&chain, vec![member]).unwrap();
    let remove = boot();
    let after = chain.read().unwrap();
    assert_eq!(
        (after.max_tokens, after.context_window, after.vision),
        (4_000.0, Some(64_000.0), false)
    );
    remove();
}

#[test]
fn a_fact_can_switch_structured_output_off_and_cannot_switch_it_on() {
    let base = cell().read().unwrap();
    let shaped = |base: &ProviderCapabilities, facts: ModelShapeFacts| {
        shape_capabilities(base, Some(&facts), false, None).unwrap()
    };
    let says = |structured_output| ModelShapeFacts {
        structured_output: Some(structured_output),
        ..ModelShapeFacts::default()
    };
    assert_ne!(shaped(&base, says(true)).structured_output, Some(true));
    let on = ProviderCapabilities {
        structured_output: Some(true),
        ..base.clone()
    };
    assert_eq!(shaped(&on, says(false)).structured_output, Some(false));
    let blind = ProviderCapabilities {
        vision: false,
        ..base
    };
    let seeing = ModelShapeFacts {
        supports_vision: Some(true),
        ..ModelShapeFacts::default()
    };
    assert!(!shaped(&blind, seeing).vision);
}
