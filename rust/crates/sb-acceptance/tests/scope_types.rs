//! `campaign/scope-types.test.ts`, case by case.

#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::scope_types::*;

fn mode_of(raw: Option<&str>) -> (ScopeGateMode, Option<String>) {
    let parsed = parse_scope_gate_mode(raw);
    (parsed.mode, parsed.warning)
}

#[test]
fn has_three_modes_and_is_off_unless_turned_on() {
    let names: Vec<&str> = SCOPE_GATE_MODES.iter().map(|m| m.as_str()).collect();
    assert_eq!(names, ["off", "shadow", "on"]);
    assert_eq!(DEFAULT_SCOPE_GATE_MODE, ScopeGateMode::Off);
    assert_eq!(SCOPE_GATE_ENV, "CAMPAIGN_SCOPE_GATE");
}

#[test]
fn reads_exactly_off_shadow_and_on() {
    for (raw, mode) in [
        ("off", ScopeGateMode::Off),
        ("shadow", ScopeGateMode::Shadow),
        ("on", ScopeGateMode::On),
        (" Shadow \n", ScopeGateMode::Shadow),
        ("ON", ScopeGateMode::On),
    ] {
        assert_eq!(mode_of(Some(raw)), (mode, None), "{raw}");
    }
}

#[test]
fn unset_or_empty_is_the_default_without_a_warning() {
    for raw in [None, Some(""), Some("   ")] {
        assert_eq!(mode_of(raw), (ScopeGateMode::Off, None));
    }
}

#[test]
fn an_unreadable_value_is_off_with_a_warning() {
    for raw in ["true", "1", "yes", "enabled", "shdow", "on;", "shadow,on"] {
        let (mode, warning) = mode_of(Some(raw));
        let warning = warning.unwrap();
        assert_eq!(mode, ScopeGateMode::Off, "{raw}");
        assert!(warning.contains("CAMPAIGN_SCOPE_GATE"), "{raw}");
        assert!(warning.contains(&format!("\"{raw}\"")), "{raw}");
        assert!(warning.contains("off"), "{raw}");
    }
}

#[test]
fn a_long_unreadable_value_is_quoted_only_in_part() {
    let (mode, warning) = mode_of(Some(&"x".repeat(500)));
    assert_eq!(mode, ScopeGateMode::Off);
    assert!(warning.unwrap().encode_utf16().count() < 200);
}

#[test]
fn acceptance_tests_live_under_one_namespace_and_one_category() {
    assert_eq!(ACCEPTANCE_TEST_NAMESPACE, "Strada.Acceptance");
    assert_eq!(ACCEPTANCE_TEST_CATEGORY, "StradaAcceptance");
}

#[test]
fn a_full_nunit_name_inside_the_namespace_is_one_of_them() {
    assert!(is_acceptance_test_name(
        "Strada.Acceptance.M2.Acceptance_M2.R01_a1b2c3"
    ));
    assert!(is_acceptance_test_name(
        "  Strada.Acceptance.M2.Acceptance_M2.R01_a1b2c3 "
    ));
    for name in [
        "Game.Tests.PlayerTests.Jump",
        "Strada.AcceptanceExtra.M2.T",
        "Strada.Acceptance",
        "Strada.Acceptance.",
        "MyGame.Strada.Acceptance.M2.T",
    ] {
        assert!(!is_acceptance_test_name(name), "{name}");
    }
}

#[test]
fn row_kinds_and_statuses_are_closed_sets() {
    let kinds: Vec<&str> = REQUIREMENT_KINDS.iter().map(|k| k.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "rule",
            "constant",
            "range",
            "input",
            "flow",
            "screen",
            "claim",
            "aspiration",
            "judgement"
        ]
    );
    let statuses: Vec<&str> = REQUIREMENT_STATUSES.iter().map(|s| s.as_str()).collect();
    assert_eq!(
        statuses,
        [
            "open",
            "passing",
            "failing",
            "check-fault",
            "unmeasured",
            "excluded",
            "waived"
        ]
    );
}
