//! The functions setup, the doctor and boot share, over odd names, keys, results and pages, as
//! `rust/fixtures/sb-app/W10-SET1/heldout-functions.ts` recorded them.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::string_slice)]

mod w10_set1_world;

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;

use sb_app::core::chain_readiness::evaluate_chain_readiness;
use sb_app::core::provider_config::{
    ProviderCredentialMap, detect_configured_provider_names, has_usable_provider_config,
    normalize_provider_names,
};
use sb_app::core::response_provider_preflight::{
    ResponseProviderPreflightFailure, ResponseProviderPreflightResult,
    format_provider_preflight_failures, preflight_response_providers,
};
use sb_app::core::setup_wizard::{
    build_setup_access_url, build_setup_ready_url, inject_setup_mode_marker,
};
use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_js::json::{self, Object, Value};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use w10_set1_world::{NoPrograms, Providers, World};

fn fixture() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sb-app/W10-SET1/heldout-functions.json"
    );
    json::parse(&sb_replay::read_to_string(path).unwrap()).unwrap()
}

fn member(value: &Value, key: &str) -> Option<Value> {
    value.as_object()?.get(key).cloned()
}

fn items(value: &Value, key: &str) -> Vec<Value> {
    match member(value, key).as_ref() {
        Some(Value::Array(items)) => items.clone(),
        _ => panic!("no {key}"),
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_string_lossy()
}

fn text_at(value: &Value, key: &str) -> String {
    text(&member(value, key).unwrap())
}

fn texts(value: &Value, key: &str) -> Vec<String> {
    items(value, key).iter().map(text).collect()
}

fn pairs(value: Option<Value>) -> Vec<(String, String)> {
    let object = value.and_then(|v| v.as_object().cloned());
    object
        .iter()
        .flat_map(Object::iter)
        .map(|(key, value)| (key.to_string_lossy(), text(value)))
        .collect()
}

fn failures(value: &Value) -> Vec<ResponseProviderPreflightFailure> {
    items(value, "failures")
        .iter()
        .map(|f| ResponseProviderPreflightFailure {
            provider_id: text_at(f, "providerId"),
            provider_name: text_at(f, "providerName"),
            detail: text_at(f, "detail"),
        })
        .collect()
}

#[test]
fn names_and_keys() {
    let fixture = fixture();
    for case in items(&fixture, "names") {
        let chain = text_at(&case, "chain");
        let names = normalize_provider_names(Some(&chain));
        assert_eq!(names, texts(&case, "names"), "{chain:?}");
    }
    assert!(normalize_provider_names(None).is_empty());
    for case in items(&fixture, "keys") {
        let keys = pairs(member(&case, "keys"));
        let keys: Vec<(&str, Option<String>)> = keys
            .iter()
            .map(|(k, v)| (k.as_str(), Some(v.clone())))
            .collect();
        let detected = detect_configured_provider_names(&keys);
        assert_eq!(detected, texts(&case, "detected"), "{keys:?}");
        for used in items(&case, "usable") {
            let name = text_at(&used, "name");
            let usable = Value::Bool(has_usable_provider_config(&name, &keys, None));
            assert_eq!(Some(usable), member(&used, "usable"), "{keys:?} {name}");
        }
    }
}

#[test]
fn verdicts() {
    for case in items(&fixture(), "verdicts") {
        let result = ResponseProviderPreflightResult {
            passed_provider_ids: texts(&case, "passed"),
            failures: failures(&case),
        };
        let said = format_provider_preflight_failures(&result.failures);
        assert_eq!(said, text_at(&case, "text"));
        let verdict = evaluate_chain_readiness(&result, &texts(&case, "requested"));
        assert_eq!(
            json::stringify(&verdict.to_value()).unwrap(),
            json::stringify(&member(&case, "verdict").unwrap()).unwrap()
        );
    }
}

#[test]
fn pages_and_addresses() {
    let fixture = fixture();
    for case in items(&fixture, "pages") {
        let marked = inject_setup_mode_marker(&text_at(&case, "html"));
        assert_eq!(marked, text_at(&case, "marked"));
    }
    for case in items(&fixture, "urls") {
        let number = |key: &str| member(&case, key).unwrap().as_number().unwrap();
        let port = number("port") as u16;
        assert_eq!(build_setup_ready_url(port), text_at(&case, "ready"));
        let access = build_setup_access_url(port, Some(number("bust")));
        assert_eq!(access, text_at(&case, "access"));
    }
}

fn credential(fields: &Value) -> ProviderCredential {
    let field = |key: &str| member(fields, key).map(|v| text(&v));
    ProviderCredential {
        api_key: field("apiKey"),
        anthropic_auth_mode: field("anthropicAuthMode").map(|mode| match mode.as_str() {
            "claude-subscription" => AnthropicAuthMode::ClaudeSubscription,
            _ => AnthropicAuthMode::ApiKey,
        }),
        anthropic_auth_token: field("anthropicAuthToken"),
        openai_auth_mode: field("openaiAuthMode").map(|mode| match mode.as_str() {
            "chatgpt-subscription" => OpenAiAuthMode::ChatgptSubscription,
            _ => OpenAiAuthMode::ApiKey,
        }),
        openai_chatgpt_auth_file: field("openaiChatgptAuthFile"),
        openai_subscription_access_token: field("openaiSubscriptionAccessToken"),
        openai_subscription_account_id: field("openaiSubscriptionAccountId"),
    }
}

#[test]
fn preflights() {
    for case in items(&fixture(), "preflights") {
        let answer = |part: &str, status| (part.to_owned(), status, "{\"data\":[]}".to_owned());
        let providers = Rc::new(Providers {
            answers: vec![
                answer("deepseek", 401.0),
                answer("groq", 500.0),
                answer("mistral", 299.0),
                answer("", 200.0),
            ],
            called: RefCell::default(),
        });
        let world = World::new();
        let deps = ProviderDeps {
            http: providers.clone(),
            env: world.env.clone(),
            spawn_sync: Rc::new(NoPrograms),
        };
        let mut credentials = ProviderCredentialMap::new();
        let given = member(&case, "credentials").unwrap();
        for (name, fields) in given.as_object().unwrap().iter() {
            credentials.insert(name.to_string_lossy(), credential(fields));
        }
        let names = texts(&case, "names");
        let models = member(&case, "models").map(|m| pairs(Some(m)));
        let base_urls = member(&case, "baseUrls").map(|u| pairs(Some(u)));
        let (asked, spoken) = (names.clone(), models.clone());
        let result = sb_rt::run(async move {
            preflight_response_providers(
                &asked,
                &credentials,
                spoken.as_deref(),
                base_urls.as_deref(),
                &deps,
            )
            .await
            .unwrap()
        })
        .unwrap();
        let recorded = member(&case, "result").unwrap();
        let recorded = ResponseProviderPreflightResult {
            passed_provider_ids: texts(&recorded, "passedProviderIds"),
            failures: failures(&recorded),
        };
        assert_eq!(result, recorded, "{names:?} {models:?}");
        let called: Vec<_> = items(&case, "called")
            .iter()
            .map(|call| match call {
                Value::Array(parts) => (text(&parts[0]), text(&parts[1]), text(&parts[2])),
                _ => panic!("no call"),
            })
            .collect();
        assert_eq!(*providers.called.borrow(), called, "{names:?} {models:?}");
    }
}
