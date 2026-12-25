//! `src/security/access-policy.test.ts`.
#![cfg(unix)]

use std::collections::HashSet;

use sb_security::security::access_policy::{
    EmptyAllowlistMode, is_allowed_by_any_of_policy, is_allowed_by_single_id_policy,
};

fn set(items: &[&'static str]) -> HashSet<&'static str> {
    items.iter().copied().collect()
}

#[test]
fn opens_single_id_access_on_empty_allowlist() {
    assert!(is_allowed_by_single_id_policy(
        &"user-1",
        &set(&[]),
        EmptyAllowlistMode::Open
    ));
}

#[test]
fn closes_single_id_access_on_empty_allowlist() {
    assert!(!is_allowed_by_single_id_policy(
        &"user-1",
        &set(&[]),
        EmptyAllowlistMode::Closed
    ));
}

#[test]
fn allows_any_of_matches_by_attribute() {
    assert!(is_allowed_by_any_of_policy(
        &"user-1",
        &set(&[]),
        &["admin", "developer"],
        &set(&["admin"]),
        EmptyAllowlistMode::Closed,
    ));
}

#[test]
fn denies_any_of_access_with_no_allowlists() {
    let attributes: [&str; 0] = [];
    assert!(!is_allowed_by_any_of_policy(
        &"user-1",
        &set(&[]),
        &attributes,
        &set(&[]),
        EmptyAllowlistMode::Closed,
    ));
}
