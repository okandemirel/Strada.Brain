//! `src/agents/resilience-messages.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_values::agents::resilience_messages::{MessageKey as M, get_resilience_message};

const ALL_KEYS: [M; 8] = [
    M::ProviderSlow,
    M::ProviderFailing,
    M::ProviderBackoff,
    M::ProviderAskUser,
    M::ProviderAbort,
    M::TaskStuck,
    M::TokenBudgetExceeded,
    M::CostBudgetExceeded,
];

const ALL_LANGUAGES: [&str; 8] = ["en", "tr", "ja", "ko", "zh", "de", "es", "fr"];

fn message(key: M, language: &str, params: Option<&Object>) -> String {
    get_resilience_message(key, language, params)
        .unwrap()
        .to_string_lossy()
}

fn retry_params() -> Object {
    [("seconds", 30.0), ("attempt", 2.0), ("max", 5.0)]
        .into_iter()
        .map(|(k, v)| (JsString::from(k), Value::Number(v)))
        .collect()
}

#[test]
fn returns_english_message_by_default() {
    assert_eq!(
        message(M::ProviderSlow, "en", None),
        "The AI provider is experiencing delays. Retrying..."
    );
}

#[test]
fn returns_turkish_message_for_tr_language() {
    assert_eq!(
        message(M::ProviderSlow, "tr", None),
        "Yapay zeka sağlayıcısı gecikme yaşıyor. Yeniden deneniyor..."
    );
}

#[test]
fn interpolates_parameters_seconds_attempt_max() {
    assert_eq!(
        message(M::ProviderFailing, "en", Some(&retry_params())),
        "The AI provider is not responding. Waiting 30s before retry (2/5)."
    );
}

#[test]
fn falls_back_to_english_for_unknown_language() {
    assert_eq!(
        message(M::ProviderAbort, "xx", None),
        "Unable to complete this task — the AI provider is not responding. Please try again later or switch to a different provider."
    );
}

#[test]
fn supports_all_5_message_keys_in_all_8_languages() {
    for language in ALL_LANGUAGES {
        for key in ALL_KEYS {
            assert!(
                !message(key, language, None).is_empty(),
                "{key:?} {language}"
            );
        }
    }
}

#[test]
fn interpolates_parameters_correctly_in_all_languages() {
    for language in ALL_LANGUAGES {
        let text = message(M::ProviderFailing, language, Some(&retry_params()));
        for placeholder in ["{seconds}", "{attempt}", "{max}"] {
            assert!(!text.contains(placeholder), "{language}: {text}");
        }
    }
}

#[test]
fn handles_case_insensitive_language_codes() {
    assert_eq!(
        message(M::ProviderSlow, "TR", None),
        message(M::ProviderSlow, "tr", None)
    );
}
