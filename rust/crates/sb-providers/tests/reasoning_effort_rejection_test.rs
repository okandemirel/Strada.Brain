//! `src/agents/providers/reasoning-effort-rejection.test.ts`
#![allow(clippy::unwrap_used)]

use sb_contracts::agents::providers::provider_core_interface::ReasoningEffort;
use sb_providers::agents::providers::reasoning_effort_rejection::*;

const OX_ALPHA_400: &str = "OpenCode (Zen/Go) API error 400: {\"error\":{\"type\":\"server_error\",\"message\":\
\"Error from provider (Console Go): Upstream request failed: [1210] This model \
always engages in thinking and cannot be disabled; please use low, high, or max\"}}";

fn refused(text: &str) -> bool {
    is_reasoning_effort_rejection(text).unwrap()
}

fn recover(text: &str, sent: ReasoningEffort) -> Option<&'static str> {
    recover_reasoning_effort(text, sent)
        .unwrap()
        .map(|e| e.as_str())
}

#[test]
fn recognises_the_live_ox_alpha_free_400() {
    assert!(refused(OX_ALPHA_400));
}

#[test]
fn recognises_a_400_that_names_the_parameter_outright() {
    assert!(refused(
        "API error 400: Unsupported value: 'reasoning_effort' does not support 'minimal'"
    ));
}

#[test]
fn leaves_other_400s_alone() {
    for other in [
        "API error 400: model 'ox-alpha' is not supported",
        "API error 400: max_tokens is too large",
        "API error 400: messages: at least one message is required",
    ] {
        assert!(!refused(other), "{other}");
    }
}

#[test]
fn does_not_fire_on_a_429_that_names_the_parameter() {
    assert!(!refused(
        "API error 429: reasoning_effort must be one of low, high — rate limited, retry later"
    ));
}

#[test]
fn does_not_fire_on_a_500_carrying_the_same_refusal_text() {
    assert!(!refused(
        "API error 500: This model always engages in thinking and cannot be disabled"
    ));
}

#[test]
fn takes_the_cheapest_value_the_endpoint_named() {
    assert_eq!(recover(OX_ALPHA_400, ReasoningEffort::Minimal), Some("low"));
}

#[test]
fn never_re_sends_the_value_that_was_just_rejected() {
    let said = "API error 400: reasoning_effort must be one of low, medium, high";
    assert_eq!(recover(said, ReasoningEffort::Low), Some("medium"));
}

#[test]
fn reads_a_supported_values_list_as_readily_as_a_please_use_list() {
    let said = "API error 400: reasoning_effort invalid. Supported values are: high, medium.";
    assert_eq!(recover(said, ReasoningEffort::Minimal), Some("medium"));
}

#[test]
fn omits_the_field_when_the_endpoint_named_nothing_to_use_instead() {
    let said = "API error 400: 'reasoning_effort' is not supported by this model";
    assert_eq!(recover(said, ReasoningEffort::Low), None);
}

#[test]
fn omits_the_field_when_the_only_value_named_is_one_we_cannot_express() {
    let said = "API error 400: reasoning_effort must be one of max";
    assert_eq!(recover(said, ReasoningEffort::Low), None);
}
