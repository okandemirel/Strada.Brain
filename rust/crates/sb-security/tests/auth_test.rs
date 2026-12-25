//! `src/security/auth.test.ts`.
#![cfg(unix)]

mod policy_common;

use sb_security::security::auth::{AuthManager, AuthOptions};

fn telegram(ids: &[i64]) -> AuthManager {
    policy_common::logger();
    AuthManager::new(ids, AuthOptions::default())
}

fn discord(users: &[&str], roles: &[&str]) -> AuthManager {
    policy_common::logger();
    AuthManager::new(
        &[],
        AuthOptions {
            allowed_discord_ids: users.iter().map(|u| (*u).to_owned()).collect(),
            allowed_discord_roles: roles.iter().map(|r| (*r).to_owned()).collect(),
        },
    )
}

fn telegram_allowed(auth: &AuthManager, id: i64) -> bool {
    auth.is_telegram_user_allowed(id).expect("an answer")
}

fn discord_allowed(auth: &AuthManager, user: &str, roles: &[&str]) -> bool {
    let roles: Vec<String> = roles.iter().map(|r| (*r).to_owned()).collect();
    auth.is_discord_user_allowed(user, &roles)
        .expect("an answer")
}

#[test]
fn telegram_returns_true_for_an_allowed_user() {
    let auth = telegram(&[100]);
    assert!(telegram_allowed(&auth, 100));
}

#[test]
fn telegram_returns_false_for_an_unauthorized_user() {
    let auth = telegram(&[100]);
    assert!(!telegram_allowed(&auth, 999));
}

#[test]
fn telegram_allows_multiple_configured_ids() {
    let auth = telegram(&[100, 200, 300]);
    assert!(telegram_allowed(&auth, 100));
    assert!(telegram_allowed(&auth, 200));
    assert!(telegram_allowed(&auth, 300));
}

#[test]
fn telegram_returns_true_when_checked_twice() {
    let auth = telegram(&[42]);
    assert!(telegram_allowed(&auth, 42));
    assert!(telegram_allowed(&auth, 42));
}

#[test]
fn discord_returns_true_for_allowed_user() {
    let auth = discord(&["user123", "user456"], &[]);
    assert!(discord_allowed(&auth, "user123", &[]));
    assert!(discord_allowed(&auth, "user456", &[]));
}

#[test]
fn discord_returns_false_for_unauthorized_user() {
    let auth = discord(&["user123"], &[]);
    assert!(!discord_allowed(&auth, "user999", &[]));
}

#[test]
fn discord_allows_users_with_allowed_roles() {
    let auth = discord(&[], &["admin", "moderator"]);
    assert!(discord_allowed(&auth, "any", &["admin"]));
    assert!(discord_allowed(&auth, "any", &["moderator", "user"]));
}

#[test]
fn discord_denies_users_without_allowed_roles() {
    let auth = discord(&[], &["admin"]);
    assert!(!discord_allowed(&auth, "any", &["user", "member"]));
}

#[test]
fn discord_allows_matching_user_id_regardless_of_roles() {
    let auth = discord(&["special"], &["admin"]);
    assert!(discord_allowed(&auth, "special", &["user"]));
}

#[test]
fn discord_returns_false_when_nothing_is_configured() {
    let auth = discord(&[], &[]);
    assert!(!discord_allowed(&auth, "any", &[]));
}

#[test]
fn discord_id_helper_checks_the_id() {
    let auth = discord(&["user123"], &[]);
    assert!(auth.is_discord_id_allowed("user123"));
    assert!(!auth.is_discord_id_allowed("user999"));
}
