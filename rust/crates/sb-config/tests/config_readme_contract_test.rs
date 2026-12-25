//! `src/config/config-readme-contract.test.ts`: `src/config/README.md` matches the schema. Its
//! `Validation Helpers` case went with the helpers (A3).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;

use sb_config::config::config_types::Config;
use sb_config::config::scope_gate_mode::ScopeGateMode;
use sb_js::Regex;
use support::Project;

fn row(variable: &str) -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../src/config/README.md");
    let readme = fs::read_to_string(path).unwrap();
    let name = format!("`{variable}`");
    readme
        .split('\n')
        .find(|line| line.contains(&name) && line.starts_with('|'))
        .unwrap_or_else(|| panic!("README table row mentioning {variable}"))
        .to_owned()
}

/// The groups of the first match.
fn found(pattern: &str, text: &str) -> Option<Vec<String>> {
    let matched = Regex::new(pattern, "").unwrap().exec(text).unwrap()?;
    Some(matched.groups.into_iter().flatten().collect())
}

/// The loaded value equals what was set, or the boot refused it.
fn ok_at(p: &Project, variable: &str, value: &str, read: fn(&Config) -> f64) -> bool {
    p.load_env(&p.env(&[(variable, value)]))
        .is_ok_and(|config| Ok(read(&config)) == value.parse())
}

fn holds_to_range(p: &Project, variable: &str, min: &str, max: &str, read: fn(&Config) -> f64) {
    let beyond = |end: &str, by: i64| (end.parse::<i64>().unwrap() + by).to_string();
    assert!(ok_at(p, variable, min, read));
    assert!(ok_at(p, variable, max, read));
    assert!(!ok_at(p, variable, &beyond(max, 1), read));
    assert!(!ok_at(p, variable, &beyond(min, -1), read));
}

#[test]
fn provider_max_concurrent_requests_documented_range_is_the_schemas_range() {
    let line = row("PROVIDER_MAX_CONCURRENT_REQUESTS");
    let range = found(r"range (\d+)\.\.(\d+)", &line).expect("README row states a range");
    holds_to_range(
        &Project::new(),
        "PROVIDER_MAX_CONCURRENT_REQUESTS",
        &range[1],
        &range[2],
        |c| c.provider_max_concurrent_requests,
    );
}

fn states_default(variable: &str, value: &str) {
    let line = row(variable);
    let pattern = format!(r"`{variable}` \(default {value}[;)]");
    assert!(found(&pattern, &line).is_some(), "{pattern}: {line}");
}

#[test]
fn multi_agent_enabled_task_delegation_enabled_documented_default_is_the_schema_prefault() {
    let config = Project::new().load(&[]);
    states_default("MULTI_AGENT_ENABLED", &config.agent.enabled.to_string());
    states_default(
        "TASK_DELEGATION_ENABLED",
        &config.delegation.enabled.to_string(),
    );
}

#[test]
fn websocket_dashboard_port_documented_default_is_the_schema_prefault() {
    let config = Project::new().load(&[]);
    let port = config.websocket_dashboard.port;
    states_default("WEBSOCKET_DASHBOARD_PORT", &port.to_string());
    assert_ne!(port, config.dashboard.port);
}

#[test]
fn campaign_scope_gate_campaign_acceptance_writer_documented_defaults_are_the_schemas() {
    let p = Project::new();
    let config = p.load(&[]);
    states_default("CAMPAIGN_SCOPE_GATE", config.campaign.scope_gate.as_str());
    let line = row("CAMPAIGN_SCOPE_GATE");
    for mode in [ScopeGateMode::Off, ScopeGateMode::Shadow, ScopeGateMode::On] {
        let read = p.load(&[("CAMPAIGN_SCOPE_GATE", mode.as_str())]);
        assert_eq!(read.campaign.scope_gate, mode);
        assert!(line.contains(&format!("`{}`", mode.as_str())));
    }
    assert!(found("any other value reads as `off`", &line).is_some());
    assert_eq!(config.campaign.acceptance_writer, None);
    states_default("CAMPAIGN_ACCEPTANCE_WRITER", "auto");
}

#[test]
fn campaign_max_requirement_rows_documented_default_and_range_are_the_schemas() {
    let p = Project::new();
    let line = row("CAMPAIGN_MAX_REQUIREMENT_ROWS");
    let stated = found(
        r"`CAMPAIGN_MAX_REQUIREMENT_ROWS` \(default (\d+), range (\d+)\.\.(\d+)[;)]",
        &line,
    )
    .expect("README row states a default and a range");
    let rows = |c: &Config| c.campaign.max_requirement_rows;
    assert_eq!(Ok(rows(&p.load(&[]))), stated[1].parse());
    holds_to_range(
        &p,
        "CAMPAIGN_MAX_REQUIREMENT_ROWS",
        &stated[2],
        &stated[3],
        rows,
    );
}
