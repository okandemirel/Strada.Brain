//! `src/config/retired-settings.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use sb_js::json::Value;
use support::Project;

const RETIRED: [&str; 7] = [
    "GOAL_MAX_RETRIES",
    "GOAL_MAX_FAILURES",
    "GOAL_PARALLEL_EXECUTION",
    "GOAL_MAX_PARALLEL",
    "STRADA_GOAL_ESCALATION_TIMEOUT_MINUTES",
    "STRADA_GOAL_MAX_REDECOMPOSITIONS",
    "STRADA_VAULT_EMBEDDING_FALLBACK",
];

fn found(pairs: &[(&str, &str)]) -> Vec<String> {
    Project::new().load(pairs).retired_settings.clone().unwrap()
}

#[test]
fn lists_every_retired_setting_the_environment_still_sets() {
    let mut pairs: Vec<(&str, &str)> = RETIRED.iter().map(|name| (*name, "1")).collect();
    pairs.push(("GOAL_MAX_DEPTH", "2"));
    assert_eq!(found(&pairs), RETIRED);
}

#[test]
fn does_not_count_a_blank_value_as_set() {
    assert!(found(&[("GOAL_MAX_PARALLEL", "  ")]).is_empty());
}

#[test]
fn lists_nothing_when_none_is_set() {
    assert!(found(&[]).is_empty());
}

#[test]
fn no_longer_refuses_to_boot_over_a_value_nothing_reads() {
    let p = Project::new();
    p.load(&[("GOAL_MAX_PARALLEL", "0"), ("GOAL_MAX_RETRIES", "9")]);
}

#[test]
fn carries_no_config_field_for_them_so_no_code_can_start_trusting_one_again() {
    let config = Project::new().load(&[]).to_value();
    let has = |value: &Value, key: &str| value.as_object().unwrap().get(key).is_some();
    for field in [
        "goalMaxRetries",
        "goalMaxFailures",
        "goalParallelExecution",
        "goalMaxParallel",
        "goal",
    ] {
        assert!(!has(&config, field), "{field}");
    }
    assert!(!has(config.get("vault").unwrap(), "embeddingFallback"));
    assert!(has(&config, "goalMaxDepth"));
}
