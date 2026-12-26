//! `src/agents/providers/subscription-credential.test.ts`.
#![allow(clippy::unwrap_used)]

use std::fs;

use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::subscription_credential::*;
use sb_replay::TempDir;

fn codex(dir: &TempDir, access_token: &str) -> SubscriptionCredentialFields {
    let file = dir.join("auth.json");
    fs::write(
        &file,
        format!(r#"{{"tokens":{{"access_token":"{access_token}","account_id":"acct-1"}}}}"#),
    )
    .unwrap();
    SubscriptionCredentialFields {
        openai_auth_mode: Some(OpenAiAuthMode::ChatgptSubscription),
        openai_chatgpt_auth_file: Some(file),
        ..Default::default()
    }
}

fn secret(
    name: &str,
    fields: &SubscriptionCredentialFields,
    api_key: Option<&str>,
) -> Option<String> {
    seat_credential_secret(name, Some(fields), api_key)
        .unwrap()
        .map(|s| s.to_string_lossy())
}

const URL: &str = "https://chatgpt.com/backend-api/codex";

fn identity_for(secret: Option<String>) -> String {
    ProviderHealthRegistry::seat_identity(Some(URL), Some("gpt-5.4"), secret.as_deref())
}

#[test]
fn a_chatgpt_re_login_is_a_new_seat_identity() {
    let dir = TempDir::new().unwrap();
    let credential = codex(&dir, "token-before");
    let before = identity_for(secret("openai", &credential, None));
    codex(&dir, "token-after");
    let after = identity_for(secret("openai", &credential, None));
    assert!(!before.ends_with("|nokey"), "{before}");
    assert_ne!(after, before);
    // The file only ever holds a fingerprint, never token material.
    assert!(!after.contains("token-after"));
}

#[test]
fn an_unchanged_token_keeps_the_identity() {
    let dir = TempDir::new().unwrap();
    let credential = codex(&dir, "same-token");
    assert_eq!(
        identity_for(secret("openai", &credential, None)),
        identity_for(secret("openai", &credential, None))
    );
}

#[test]
fn a_claude_subscription_is_fingerprinted_by_its_bearer_token() {
    let claude = |token: &str| {
        let fields = SubscriptionCredentialFields {
            anthropic_auth_mode: Some(AnthropicAuthMode::ClaudeSubscription),
            anthropic_auth_token: Some(token.to_owned()),
            ..Default::default()
        };
        secret("claude", &fields, None)
    };
    assert!(claude("tok-a").is_some());
    assert_ne!(identity_for(claude("tok-a")), identity_for(claude("tok-b")));
}

#[test]
fn an_api_key_seat_is_still_fingerprinted_by_its_key() {
    for (name, key) in [("deepseek", "sk-1"), ("claude", "sk-ant")] {
        let fields = SubscriptionCredentialFields {
            api_key: Some(key.to_owned()),
            ..Default::default()
        };
        assert_eq!(secret(name, &fields, Some(key)).as_deref(), Some(key));
    }
}

#[test]
fn a_subscription_with_no_readable_token_falls_back_to_no_fingerprint() {
    let dir = TempDir::new().unwrap();
    let fields = SubscriptionCredentialFields {
        openai_auth_mode: Some(OpenAiAuthMode::ChatgptSubscription),
        openai_chatgpt_auth_file: Some(dir.join("missing.json")),
        ..Default::default()
    };
    assert_eq!(secret("openai", &fields, None), None);
}
