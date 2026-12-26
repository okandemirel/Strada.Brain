//! The "delegation config schema" cases of `agents/multi/delegation/delegation-types.test.ts`:
//! the schema of `config.ts` read for the delegation fields.

#![allow(clippy::unwrap_used)]

use sb_config::config::config_schema::config_schema;
use sb_js::json::{Object, Value};

/// `configSchema.safeParse` of the least configuration and these fields.
fn parse(extra: &[(&str, &str)]) -> Result<Value, ()> {
    let mut input = Object::new();
    input.insert("unityProjectPath", "/tmp/test");
    // In two pieces, so that no committed line is shaped like a provider key.
    input.insert(
        "anthropicApiKey",
        format!("sk-{}", "test-key-123456").as_str(),
    );
    for (name, value) in extra {
        input.insert(*name, *value);
    }
    config_schema()
        .safe_parse(Value::Object(input))
        .map_err(|_| ())
}

fn text(data: &Value, key: &str) -> String {
    data.get(key)
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy()
}

fn number(data: &Value, key: &str) -> f64 {
    data.get(key).and_then(Value::as_number).unwrap()
}

#[test]
fn validates_task_delegation_enabled_defaults_to_false() {
    let data = parse(&[]).unwrap();
    assert_eq!(data.get("taskDelegationEnabled"), Some(&Value::Bool(false)));
}

#[test]
fn validates_agent_max_delegation_depth_defaults_to_2() {
    assert_eq!(number(&parse(&[]).unwrap(), "agentMaxDelegationDepth"), 2.0);
}

#[test]
fn validates_agent_max_concurrent_delegations_defaults_to_3() {
    let data = parse(&[]).unwrap();
    assert_eq!(number(&data, "agentMaxConcurrentDelegations"), 3.0);
}

#[test]
fn defaults_all_4_tiers_to_empty_so_they_are_derived_from_the_live_catalog() {
    let data = parse(&[]).unwrap();
    for key in [
        "delegationTierLocal",
        "delegationTierCheap",
        "delegationTierStandard",
        "delegationTierPremium",
    ] {
        assert_eq!(text(&data, key), "", "{key}");
    }
}

#[test]
fn still_accepts_an_explicit_provider_model_pin_for_each_tier() {
    let data = parse(&[
        ("delegationTierLocal", "ollama:llama3.3"),
        ("delegationTierCheap", "deepseek:deepseek-chat"),
        ("delegationTierStandard", "claude:claude-sonnet-5"),
        ("delegationTierPremium", "claude:claude-opus-5"),
    ])
    .unwrap();
    assert_eq!(
        text(&data, "delegationTierStandard"),
        "claude:claude-sonnet-5"
    );
    assert_eq!(text(&data, "delegationTierPremium"), "claude:claude-opus-5");
}

#[test]
fn validates_delegation_verbosity_defaults_to_normal() {
    assert_eq!(text(&parse(&[]).unwrap(), "delegationVerbosity"), "normal");
}

#[test]
fn rejects_invalid_delegation_verbosity() {
    assert!(parse(&[("delegationVerbosity", "debug")]).is_err());
}

#[test]
fn validates_agent_max_delegation_depth_rejects_out_of_range() {
    assert!(parse(&[("agentMaxDelegationDepth", "0")]).is_err());
}

#[test]
fn validates_delegation_types_as_optional_json_string() {
    let custom = r#"[{"name":"custom","tier":"premium","timeoutMs":60000,"maxIterations":5}]"#;
    let data = parse(&[("delegationTypes", custom)]).unwrap();
    assert_eq!(text(&data, "delegationTypes"), custom);
}
