//! `tests/vault/config.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use support::Project;

#[test]
fn exposes_vault_enabled_defaulting_to_false() {
    assert!(!Project::new().load(&[]).vault.enabled);
}

#[test]
fn parses_vault_enabled_true_from_the_environment() {
    let config = Project::new().load(&[("STRADA_VAULT_ENABLED", "true")]);
    assert!(config.vault.enabled);
}

#[test]
fn defaults_the_write_hook_budget_and_the_debounce() {
    let config = Project::new().load(&[]);
    assert_eq!(config.vault.write_hook_budget_ms, 200.0);
    assert_eq!(config.vault.debounce_ms, 800.0);
}

#[test]
fn enables_the_self_vault_by_default_and_lets_it_be_turned_off() {
    let p = Project::new();
    assert!(p.load(&[]).vault.self_vault.enabled);
    let config = p.load(&[("STRADA_VAULT_SELF_ENABLED", "false")]);
    assert!(!config.vault.self_vault.enabled);
}
