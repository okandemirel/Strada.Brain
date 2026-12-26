//! `response-provider-preflight.test.ts`: the probe runs with no logger set up.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

mod w10_set1_world;

use std::rc::Rc;

use sb_app::core::provider_config::ProviderCredentialMap;
use sb_app::core::response_provider_preflight::{
    PreflightDeps, ResponseProviderPreflightResult, preflight_response_providers,
};
use sb_config::config::config_types::types::providers::AnthropicAuthMode;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use w10_set1_world::{NoPrograms, World};

/// The preflight of `name` over the sink, and the requests the sink got.
fn probe(
    name: &'static str,
    credential: Option<ProviderCredential>,
) -> (Vec<String>, usize, Vec<(String, String)>) {
    let world = World::new();
    let deps = PreflightDeps::new(ProviderDeps {
        http: world.sink.clone(),
        env: world.env.clone(),
        spawn_sync: Rc::new(NoPrograms),
    });
    let mut credentials = ProviderCredentialMap::new();
    if let Some(credential) = credential {
        credentials.insert(name.to_owned(), credential);
    }
    let result: ResponseProviderPreflightResult = sb_rt::run(async move {
        preflight_response_providers(&[name.to_owned()], &credentials, None, None, &deps)
            .await
            .unwrap()
    })
    .unwrap();
    let requests = world.sink.requests.borrow().clone();
    (result.passed_provider_ids, result.failures.len(), requests)
}

fn key(value: &str) -> Option<ProviderCredential> {
    Some(ProviderCredential {
        api_key: Some(value.to_owned()),
        ..ProviderCredential::default()
    })
}

fn get(url: &str) -> (String, String) {
    (url.to_owned(), "GET".to_owned())
}

#[test]
fn passes_openai_compatible_provider_preflight_without_an_initialized_logger() {
    let (passed, failures, requests) = probe("openai", key(concat!("s", "k-test")));
    assert_eq!((passed, failures), (vec!["openai".to_owned()], 0));
    assert!(requests.contains(&get("https://api.openai.com/v1/models")));
}

#[test]
fn passes_claude_preflight_without_an_initialized_logger() {
    let (passed, failures, requests) = probe("claude", key("claude-key"));
    assert_eq!((passed, failures), (vec!["claude".to_owned()], 0));
    // `models.list({ limit: 1 })` of the SDK.
    assert_eq!(
        requests,
        [get("https://api.anthropic.com/v1/models?limit=1")]
    );
}

#[test]
fn passes_claude_subscription_token_preflight_without_an_initialized_logger() {
    let credential = ProviderCredential {
        anthropic_auth_mode: Some(AnthropicAuthMode::ClaudeSubscription),
        anthropic_auth_token: Some("claude-subscription-token-123456".to_owned()),
        ..ProviderCredential::default()
    };
    let (passed, failures, requests) = probe("claude", Some(credential));
    assert_eq!((passed, failures), (vec!["claude".to_owned()], 0));
    assert_eq!(
        requests,
        [get("https://api.anthropic.com/v1/models?limit=1")]
    );
}

#[test]
fn passes_ollama_preflight_without_an_initialized_logger() {
    let (passed, failures, requests) = probe("ollama", None);
    assert_eq!((passed, failures), (vec!["ollama".to_owned()], 0));
    assert!(requests.contains(&get("http://localhost:11434/api/tags")));
}
