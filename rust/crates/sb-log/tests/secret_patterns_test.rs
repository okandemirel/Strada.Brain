//! `secret-patterns.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use common::fake_key;
use sb_js::json::{self, Object, Value};
use sb_js::{JsString, len16};
use sb_log::secret_patterns::{
    MAX_OUTPUT_LENGTH, apply_secret_patterns, default_secret_patterns, redact_secrets,
    redact_secrets_deep, sanitize_secrets, sanitize_secrets_quiet, set_sanitization_callback,
    stringify_redacted,
};

fn apply(input: &str, max: f64) -> String {
    apply_secret_patterns(&input.into(), default_secret_patterns(), max)
        .unwrap()
        .content
        .to_utf8()
        .unwrap()
}

fn sanitized(input: &str) -> String {
    sanitize_secrets(input).unwrap().to_utf8().unwrap()
}

#[test]
fn redacts_each_match_from_its_own_text_no_cross_record_host_stamping() {
    let input = "primary postgres://user:pass1@host-a.example:5432/db \
                 replica postgres://user:pass2@host-b.example:5432/db";
    let content = apply(input, MAX_OUTPUT_LENGTH);
    assert!(content.contains("@host-a.example:5432/db"));
    assert!(content.contains("@host-b.example:5432/db"));
    assert!(!content.contains("pass1"));
    assert!(!content.contains("pass2"));
    assert_eq!(content.matches("[REDACTED_CREDENTIALS]").count(), 2);
}

#[test]
fn does_not_expand_function_redaction_output_password_containing_dollar_amp() {
    let content = apply(
        "db postgres://user:p$&ss-word@host-c.example:5432/db",
        MAX_OUTPUT_LENGTH,
    );
    assert!(content.contains("@host-c.example:5432/db"));
    assert!(!content.contains("p$&ss-word"));
    assert!(content.contains("[REDACTED_CREDENTIALS]"));
}

#[test]
fn preserves_group_ref_1_string_redactions_for_env_value() {
    let content = apply(
        "MY_SECRET_TOKEN=supersecretvalue1234567890",
        MAX_OUTPUT_LENGTH,
    );
    assert!(content.contains("MY_SECRET_TOKEN=[REDACTED]"));
    assert!(!content.contains("supersecretvalue1234567890"));
}

#[test]
fn does_not_flag_the_sk_inside_a_workspace_lease_path_segment_task_hex() {
    let input = "/var/folders/xx/T/strada-workspaces/task-2b4261e9f03c17f4abcd/Assets";
    assert_eq!(apply(input, MAX_OUTPUT_LENGTH), input);
}

#[test]
fn still_flags_a_real_openai_key_at_a_word_boundary() {
    let key = fake_key("sk-", "2b4261e9f03c17f4abcdefgh");
    let content = apply(&format!("key: {key}"), MAX_OUTPUT_LENGTH);
    assert!(content.contains("[REDACTED_OPENAI_KEY]"));
    assert!(!content.contains(&key));
}

thread_local! {
    static EVENTS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// The callback is the process's: one test counts at a time, each on its own thread.
fn counting() -> MutexGuard<'static, ()> {
    static CALLBACK: Mutex<()> = Mutex::new(());
    let guard = CALLBACK.lock().unwrap_or_else(PoisonError::into_inner);
    set_sanitization_callback(Some(Arc::new(|n| EVENTS.with_borrow_mut(|e| e.push(n)))));
    EVENTS.with_borrow_mut(Vec::clear);
    guard
}

fn events() -> Vec<usize> {
    EVENTS.with_borrow(Vec::clone)
}

const BEARER_LINE: &str = "Authorization: Bearer abc123def456ghi789jkl012";

#[test]
fn sanitize_secrets_quiet_redacts_but_does_not_fire_the_sanitization_callback() {
    let _counting = counting();
    let out = sanitize_secrets_quiet(BEARER_LINE)
        .unwrap()
        .to_string_lossy();
    assert!(out.contains("[REDACTED]"));
    assert!(!out.contains("abc123def456ghi789jkl012"));
    assert!(events().is_empty());
}

#[test]
fn sanitize_secrets_still_fires_the_callback_emitting_variant_unchanged() {
    let _counting = counting();
    let out = sanitized(BEARER_LINE);
    assert!(out.contains("[REDACTED]"));
    assert_eq!(events().len(), 1);
}

#[test]
fn does_not_fire_the_callback_when_there_is_nothing_to_redact() {
    let _counting = counting();
    sanitized("just a plain log line with no secrets");
    assert!(events().is_empty());
}

fn project_key() -> String {
    fake_key(
        "sk-proj-",
        "abc123DEF456ghi789JKL012mno345PQR678stu901VWX234",
    )
}

fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(entries.into_iter().collect::<Object>())
}

fn text_of(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap().to_string_lossy()
}

#[test]
fn redact_secrets_redacts_but_never_truncates() {
    let key = project_key();
    let long = format!("{} {key}", "x".repeat(20_000));
    let out = redact_secrets(&long).unwrap();
    assert!(!out.contains(&key));
    assert!(out.starts_with(&"x".repeat(20_000)));
    assert!(!out.contains("(truncated)"));
    // The display path keeps its cap.
    assert!((len16(&sanitized(&long)) as f64) < MAX_OUTPUT_LENGTH + 100.0);
}

#[test]
fn stringify_redacted_keeps_json_valid_where_regexes_over_the_serialized_form_broke_it() {
    let value = object([
        ("token", "abcdefghijklmnopqrstuvwxyz".into()),
        ("note", "keep me".into()),
    ]);
    // The old storage form: redaction ate the key/value quotes.
    assert!(json::parse(&sanitized(&json::stringify(&value).unwrap())).is_err());
    let parsed = json::parse(&stringify_redacted(&value).unwrap().unwrap()).unwrap();
    assert_eq!(text_of(parsed.get("token")), "[REDACTED_SECRET]");
    assert_eq!(text_of(parsed.get("note")), "keep me");
}

#[test]
fn round_trips_a_structure_larger_than_the_display_cap() {
    let key = project_key();
    let output = "line\n".repeat(4000);
    let input = object([
        ("path", "a.cs".into()),
        ("auth", format!("Bearer {key}").into()),
    ]);
    let steps = Value::Array(vec![object([
        ("toolName", "file_read".into()),
        ("output", output.as_str().into()),
        ("input", input),
    ])]);
    let parsed = json::parse(&stringify_redacted(&steps).unwrap().unwrap()).unwrap();
    let step = parsed.as_array().unwrap().first().unwrap();
    assert_eq!(text_of(step.get("output")), output);
    assert!(!text_of(step.get("input").unwrap().get("auth")).contains(&key));
}

/// An owned value holds no cycle; a repeated subtree stands in for the shared one.
#[test]
fn redact_secrets_deep_redacts_nested_leaves_and_secret_bearing_keys_and_survives_cycles() {
    let key = project_key();
    let nested = object([(key.as_str(), 1.0.into())]);
    let list = Value::Array(vec![format!("use {key}").into()]);
    let value = object([
        ("list", list),
        ("nested", nested.clone()),
        ("again", nested),
    ]);
    let out = redact_secrets_deep(&value).unwrap();
    assert!(!json::stringify(&out).unwrap().contains(&key));
    for name in ["nested", "again"] {
        let first: Vec<&JsString> = out.get(name).unwrap().as_object().unwrap().keys().collect();
        assert!(first[0].to_string_lossy().contains("REDACTED"));
    }
}

fn redact(input: &str) -> String {
    apply(input, f64::INFINITY)
}

#[test]
fn leaves_code_alone() {
    for code in [
        "var cacheKey = BuildCacheKeyForPlayerProfile(profile);",
        "using MonoBehaviourExtensions.Runtime.PlayerControllerComponents;",
        "string token = tokenProvider.GetAccessTokenForCurrentUser();",
    ] {
        assert_eq!(redact(code), code);
    }
}

#[test]
fn redacts_key_material() {
    let begin = fake_key("-----BEGIN RSA PRIVATE", " KEY-----");
    let encrypted = fake_key("ENCRYPTED PRIVATE", " KEY-----");
    let discord = fake_key(
        "N",
        "zAwMDAwMDAwMDAwMDAwMDAwN2FiY2Rl.ZZZZZZ.xxxxxxxxxxxxxxxxxxxx",
    );
    for (input, secret_part) in [
        (
            format!("{begin}\nMIIEowIBAAKCAQEAw5f0partial"),
            "MIIEowIBAAKCAQEAw5f0partial",
        ),
        (
            format!("-----BEGIN {encrypted}\nMIIFHDBOBgkqhkiG9w0BBQ0w\n-----END {encrypted}"),
            "MIIFHDBOBgkqhkiG9w0BBQ0w",
        ),
        (
            "postgres://admin:p@ss@db.internal:5432/app".to_owned(),
            "ss@db",
        ),
        (
            "password = \"hunter2hunter2hunter2hunter2\"".to_owned(),
            "hunter2hunter2",
        ),
        (format!("Bot token is {discord} for app"), "NzAwMDAw"),
    ] {
        assert!(!redact(&input).contains(secret_part), "{secret_part}");
    }
}

#[test]
fn keeps_the_host_of_a_db_url_whose_password_contains_at() {
    assert_eq!(
        redact("postgres://admin:p@ss@db.internal:5432/app"),
        "postgres://[REDACTED_CREDENTIALS]@db.internal:5432/app"
    );
}

fn opencode_key() -> String {
    fake_key("oc_sk_", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4")
}

#[test]
fn redacts_a_bare_key_and_keys_inside_prose() {
    let key = opencode_key();
    for text in [
        key.clone(),
        format!("provider said: {key} rejected"),
        format!("Authorization header held {key}"),
    ] {
        let out = sanitized(&text);
        assert!(!out.contains(&key));
        assert!(out.contains("[REDACTED_OPENCODE_KEY]"));
    }
}

#[test]
fn does_not_match_inside_a_longer_word() {
    let key = opencode_key();
    let task = format!("task-{}", "a".repeat(24));
    let out = sanitized(&format!("see foo{key} and {task}"));
    assert!(out.contains(&format!("foo{key}")));
    assert!(out.contains(&task));
}
