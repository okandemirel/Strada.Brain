//! `secret-sanitizer.test.ts`.

#![allow(clippy::unwrap_used)]

mod common;

use common::fake_key;
use sb_js::json::{Object, Value};
use sb_js::jsre::RegExp;
use sb_js::len16;
use sb_log::sanitize_secrets;
use sb_log::secret_sanitizer::{
    Redaction, SanitizationStats, SanitizeOptions, SecretPattern, SecretSanitizer,
    create_sanitization_report, has_secrets, sanitize_secrets_deep,
};

struct Sanitized {
    content: String,
    was_sanitized: bool,
    stats: SanitizationStats,
}

fn run(sanitizer: &SecretSanitizer, content: &str) -> Sanitized {
    let r = sanitizer.sanitize(content).unwrap();
    Sanitized {
        content: r.content.to_utf8().unwrap(),
        was_sanitized: r.was_sanitized,
        stats: r.stats,
    }
}

fn sanitize(content: &str) -> Sanitized {
    run(&SecretSanitizer::default(), content)
}

fn matches(result: &Sanitized, pattern: &str) -> Option<f64> {
    result
        .stats
        .matches_by_pattern
        .get(pattern)
        .and_then(Value::as_number)
}

/// The sanitizer replaced something and left `marker` behind.
fn redacted_as(content: &str, marker: &str) -> Sanitized {
    let result = sanitize(content);
    assert!(result.was_sanitized);
    assert!(result.content.contains(marker), "{}", result.content);
    result
}

const LOWER: &str = "abcdefghijklmnopqrstuvwxyz123456";
const REVERSED: &str = "zyxwvutsrqponmlkjihgfedcba654321";

fn openai() -> String {
    fake_key("sk-", LOWER)
}

#[test]
fn should_redact_standard_openai_api_keys() {
    let result = sanitize(&format!("My API key is {}", openai()));
    assert!(result.was_sanitized);
    assert_eq!(result.content, "My API key is [REDACTED_OPENAI_KEY]");
    assert_eq!(matches(&result, "openai_api_key"), Some(1.0));
}

#[test]
fn should_redact_openai_project_keys() {
    let key = fake_key("sk-proj-", "abcdefghijklmnopqrstuvwxyz123456789");
    redacted_as(
        &format!("Project key: {key}"),
        "[REDACTED_OPENAI_PROJECT_KEY]",
    );
}

#[test]
fn should_handle_multiple_openai_keys() {
    let result = sanitize(&format!(
        "Keys: {} and {}",
        openai(),
        fake_key("sk-", REVERSED)
    ));
    assert_eq!(result.stats.total_matches, 2);
    assert_eq!(result.content.matches("[REDACTED_OPENAI_KEY]").count(), 2);
}

#[test]
fn should_redact_github_personal_access_tokens_ghp() {
    let content = format!("Token: {}", fake_key("ghp_", LOWER));
    redacted_as(&content, "[REDACTED_GITHUB_TOKEN]");
}

#[test]
fn should_redact_github_oauth_tokens_gho() {
    let content = format!("OAuth: {}", fake_key("gho_", LOWER));
    redacted_as(&content, "[REDACTED_GITHUB_TOKEN]");
}

#[test]
fn should_redact_github_fine_grained_pats() {
    let key = fake_key(
        "github_pat_",
        "abcdefghijklmnopqrstuvwxyz_123456789abcdefghijklmnopqrstuvwxyz",
    );
    redacted_as(&format!("PAT: {key}"), "[REDACTED_GITHUB_PAT]");
}

#[test]
fn should_redact_slack_bot_tokens_xoxb() {
    let content = format!("Bot token: {}", fake_key("xoxb-", "fake-token-for-test"));
    redacted_as(&content, "[REDACTED_SLACK_TOKEN]");
}

#[test]
fn should_redact_slack_user_tokens_xoxp() {
    let content = format!("User token: {}", fake_key("xoxp-", "fake-token-for-test"));
    redacted_as(&content, "[REDACTED_SLACK_TOKEN]");
}

#[test]
fn should_redact_slack_webhooks() {
    let url = fake_key(
        "https://hooks.slack.com/services/",
        "TFAKE/BFAKE/XXXXXXXXXXXX",
    );
    redacted_as(&format!("Webhook: {url}"), "[REDACTED_SLACK_WEBHOOK]");
}

const JWT_HEADER: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9";

#[test]
fn should_redact_bearer_tokens() {
    let result = sanitize(&format!("Authorization: Bearer {JWT_HEADER}"));
    assert!(result.was_sanitized);
    assert_eq!(result.content, "Authorization: Bearer [REDACTED]");
}

#[test]
fn should_handle_lowercase_bearer() {
    redacted_as(
        &format!("authorization: bearer {JWT_HEADER}"),
        "Bearer [REDACTED]",
    );
}

fn private_key(kind: &str, body: &str) {
    let label = fake_key(kind, " KEY-----");
    let result = sanitize(&format!("-----BEGIN {label}\n{body}\n-----END {label}"));
    assert!(result.was_sanitized);
    assert_eq!(result.content, "[REDACTED_PRIVATE_KEY]");
}

#[test]
fn should_redact_rsa_private_keys() {
    private_key(
        "RSA PRIVATE",
        "MIIEpQIBAAKCAQEA0Z3VS5JJcds3xfn/ygWyF8PbnGy0AHB7MhgwMbRvI0MBZhpJ\n[...more content...]",
    );
}

#[test]
fn should_redact_openssh_private_keys() {
    let body = format!(
        "b3BlbnNzaC1rZXktdj{}",
        fake_key("EAA", "AAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW")
    );
    private_key("OPENSSH PRIVATE", &body);
}

#[test]
fn should_redact_ec_private_keys() {
    private_key(
        "EC PRIVATE",
        "MHQCAQEEIBkMCxBh8rS2CBwI6MQkGRL0M0R0RLzBFXu0GHZdypPCoAcGBSuBBAAK",
    );
}

#[test]
fn should_redact_passwords_in_connection_strings() {
    let result = redacted_as(
        "Server=myServer;Database=myDB;User Id=myUser;Password=mySecretPassword123;",
        "password=[REDACTED]",
    );
    assert!(!result.content.contains("mySecretPassword123"));
}

#[test]
fn should_handle_pwd_shorthand() {
    let result = sanitize("Data Source=server;Initial Catalog=db;User ID=user;pwd=secret123;");
    assert!(result.was_sanitized);
    assert!(!result.content.contains("secret123"));
}

#[test]
fn should_redact_postgresql_urls_with_credentials() {
    let result = sanitize("DATABASE_URL=postgres://user:password123@localhost:5432/mydb");
    assert!(result.was_sanitized);
    assert!(!result.content.contains("password123"));
    assert!(!result.content.contains("user:"));
}

#[test]
fn should_redact_mongodb_urls() {
    let result = sanitize("MONGO_URI=mongodb://admin:secret123@mongodb.example.com:27017/admin");
    assert!(result.was_sanitized);
    assert!(!result.content.contains("secret123"));
}

#[test]
fn redacts_each_db_url_with_its_own_scheme_and_host_m10() {
    let result = sanitize("a postgres://u:pw1xyz@db1.example.com b mysql://x:pw2xyz@db2.host.io");
    assert!(!result.content.contains("pw1xyz"));
    assert!(!result.content.contains("pw2xyz"));
    assert!(
        result
            .content
            .contains("postgres://[REDACTED_CREDENTIALS]@db1.example.com")
    );
    assert!(
        result
            .content
            .contains("mysql://[REDACTED_CREDENTIALS]@db2.host.io")
    );
}

#[test]
fn does_not_re_inject_plaintext_via_a_dollar_amp_bearing_host_m10() {
    let result = sanitize("postgres://u:secretpw@h$&x.com and mysql://a:other@db2.io");
    assert!(!result.content.contains("u:secretpw"));
    assert!(!result.content.contains("secretpw"));
}

#[test]
fn should_redact_jwt_tokens() {
    redacted_as(
        &format!(
            "token={JWT_HEADER}.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U"
        ),
        "[REDACTED_JWT]",
    );
}

#[test]
fn should_redact_aws_access_key_ids() {
    let content = format!("Key: {}", fake_key("AKIA", "IOSFODNN7EXAMPLE"));
    redacted_as(&content, "[REDACTED_AWS_KEY]");
}

#[test]
fn should_redact_aws_secret_access_keys() {
    redacted_as(
        "aws_secret_access_key=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        "[REDACTED_AWS_SECRET]",
    );
}

#[test]
fn should_redact_env_values() {
    let content = format!(
        "API_KEY={}\nSECRET_TOKEN=mysecrettoken123\nDB_PASSWORD=supersecret",
        openai()
    );
    let result = sanitize(&content);
    assert!(result.was_sanitized);
    assert!(!result.content.contains(&openai()));
    assert!(!result.content.contains("mysecrettoken123"));
    assert!(!result.content.contains("supersecret"));
    assert!(result.content.contains("API_KEY=[REDACTED"));
    assert!(result.content.contains("SECRET_TOKEN=[REDACTED"));
}

#[test]
fn should_redact_discord_bot_tokens() {
    let token = fake_key(
        "N",
        "zAwMDAwMDAwMDAwMDAwMDAwN2FiY2Rl.ZZZZZZ.xxxxxxxxxxxxxxxxxxxx",
    );
    redacted_as(
        &format!("Bot token is {token} for app"),
        "[REDACTED_DISCORD_TOKEN]",
    );
}

#[test]
fn should_redact_telegram_bot_tokens() {
    let token = fake_key("1234567890:", "ABCdefGHIjklMNOpqrsTUVwxyz12345");
    redacted_as(&format!("Bot token: {token}"), "[REDACTED_TELEGRAM_TOKEN]");
}

fn capped(max: f64) -> SecretSanitizer {
    SecretSanitizer::new(SanitizeOptions {
        max_length: Some(max),
        ..SanitizeOptions::default()
    })
}

#[test]
fn should_truncate_content_exceeding_max_length() {
    let result = run(&capped(100.0), &"a".repeat(10_000));
    assert!(len16(&result.content) <= 120);
    assert!(result.content.contains("... (truncated)"));
    assert!(result.was_sanitized);
}

#[test]
fn should_not_truncate_content_under_max_length() {
    assert_eq!(
        run(&capped(1000.0), "Short content").content,
        "Short content"
    );
}

#[test]
fn should_handle_multiple_different_secret_types() {
    let openai = openai();
    let github = fake_key("ghp_", LOWER);
    let slack = fake_key("xoxb-", "fake-token-for-test");
    let content = format!(
        "\n        OpenAI: {openai}\n        GitHub: {github}\n        Slack: {slack}\n        Password: secret12345\n      "
    );
    let result = sanitize(&content);
    assert!(result.stats.total_matches >= 3);
    assert!(!result.content.contains(&openai));
    assert!(!result.content.contains(&github));
    assert!(!result.content.contains(&fake_key("xoxb-", "1234567890")));
}

fn contains(content: &str) -> bool {
    SecretSanitizer::default()
        .contains_secrets(content)
        .unwrap()
}

#[test]
fn should_return_true_when_secrets_are_present() {
    let key = fake_key("sk-", "abc123def456ghi789jkl012mno345pqr678stu");
    assert!(contains(&format!("Key: {key}")));
    let token = fake_key("ghp_", "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx");
    assert!(contains(&format!("Token: {token}")));
}

#[test]
fn should_return_false_when_no_secrets_are_present() {
    assert!(!contains("This is normal text"));
    assert!(!contains("function test() { return 42; }"));
}

#[test]
fn should_support_additional_custom_patterns() {
    let sanitizer = SecretSanitizer::new(SanitizeOptions {
        additional_patterns: vec![SecretPattern {
            name: "custom_secret".to_owned(),
            pattern: RegExp::from_str("CUSTOM_[A-Z_]{10,}", "g").unwrap(),
            redaction: Redaction::template("[CUSTOM_REDACTED]"),
        }],
        ..SanitizeOptions::default()
    });
    let result = run(&sanitizer, "Custom: CUSTOM_SECRET_KEY");
    assert!(result.content.contains("[CUSTOM_REDACTED]"));
}

fn excluding(names: &[&str]) -> SecretSanitizer {
    SecretSanitizer::new(SanitizeOptions {
        exclude_patterns: names.iter().map(|n| (*n).to_owned()).collect(),
        ..SanitizeOptions::default()
    })
}

#[test]
fn should_support_excluding_default_patterns() {
    let sanitizer = excluding(&["openai_api_key"]);
    let _ = run(&sanitizer, &format!("Key: {}", openai()));
    assert!(!sanitizer.get_active_patterns().contains(&"openai_api_key"));
}

#[test]
fn should_return_list_of_active_pattern_names() {
    let sanitizer = SecretSanitizer::default();
    let patterns = sanitizer.get_active_patterns();
    for name in ["openai_api_key", "github_token", "slack_token"] {
        assert!(patterns.contains(&name));
    }
    assert!(patterns.len() > 10);
}

#[test]
fn should_reflect_excluded_patterns() {
    let sanitizer = excluding(&["openai_api_key", "github_token"]);
    let patterns = sanitizer.get_active_patterns();
    assert!(!patterns.contains(&"openai_api_key"));
    assert!(!patterns.contains(&"github_token"));
}

#[test]
fn should_track_bytes_removed_correctly() {
    assert!(sanitize(&openai()).stats.bytes_removed > 0.0);
}

#[test]
fn never_reports_negative_bytes_removed_when_the_marker_is_longer_than_the_secret_l9() {
    let result = sanitize("pwd=abcd");
    assert!(result.content.contains("[REDACTED]"));
    assert!(result.stats.bytes_removed >= 0.0);
}

#[test]
fn counts_truncated_source_bytes_not_the_marker_length_l9() {
    let result = run(&capped(100.0), &"x".repeat(160));
    assert!(result.was_sanitized);
    assert_eq!(result.stats.bytes_removed, 60.0);
}

#[test]
fn should_track_matches_by_pattern() {
    let content = format!(
        "\n        {}\n        {}\n        {}\n      ",
        openai(),
        fake_key("sk-", REVERSED),
        fake_key("ghp_", LOWER)
    );
    let result = sanitize(&content);
    assert_eq!(matches(&result, "openai_api_key"), Some(2.0));
    assert_eq!(matches(&result, "github_token"), Some(1.0));
}

#[test]
fn sanitize_secrets_should_work_without_creating_instance() {
    let result = sanitize_secrets(format!("Key: {}", openai())).unwrap();
    assert!(result.to_string_lossy().contains("[REDACTED_OPENAI_KEY]"));
}

#[test]
fn has_secrets_should_detect_secrets() {
    assert!(has_secrets(format!("Key: {}", openai())).unwrap());
    assert!(!has_secrets("normal text").unwrap());
}

#[test]
fn should_aggregate_stats_from_multiple_results() {
    let sanitizer = SecretSanitizer::default();
    let results: Vec<_> = [openai(), fake_key("ghp_", LOWER), "normal text".to_owned()]
        .iter()
        .map(|c| sanitizer.sanitize(c.as_str()).unwrap())
        .collect();
    let report = create_sanitization_report(&results, "test-batch");
    let number = |key: &str| report.get(key).and_then(Value::as_number).unwrap();
    assert_eq!(report.get("context"), Some(&Value::from("test-batch")));
    assert_eq!(number("totalOperations"), 3.0);
    assert_eq!(number("totalMatches"), 2.0);
    assert!((number("sanitizationRate") - 2.0 / 3.0).abs() < 0.005);
    assert!(
        report
            .get("uniquePatternsHit")
            .unwrap()
            .as_array()
            .is_some()
    );
}

#[test]
fn should_not_modify_content_without_secrets() {
    let content = "This is a normal log message with no sensitive data.";
    let result = sanitize(content);
    assert_eq!(result.content, content);
    assert!(!result.was_sanitized);
    assert_eq!(result.stats.total_matches, 0);
}

#[test]
fn should_handle_code_without_secrets() {
    let content = "\n        function calculateSum(a: number, b: number): number {\n          return a + b;\n        }\n      ";
    let result = sanitize(content);
    assert_eq!(result.content, content);
    assert!(!result.was_sanitized);
}

#[test]
fn should_handle_empty_content() {
    let result = sanitize("");
    assert_eq!(result.content, "");
    assert!(!result.was_sanitized);
}

#[test]
fn should_handle_very_long_secrets() {
    let result = sanitize(&fake_key("sk-", &"a".repeat(100)));
    assert!(result.was_sanitized);
    assert!(!result.content.contains(&fake_key("sk-", &"a".repeat(50))));
}

#[test]
fn should_handle_secrets_at_boundaries() {
    let key = fake_key("sk-", "abc123def456ghi789jkl012mno345pqr678stu");
    let result = sanitize(&format!("start {key} end"));
    assert!(result.content.contains("[REDACTED_OPENAI_KEY]"));
}

fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(entries.into_iter().collect::<Object>())
}

fn text_of(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap().to_string_lossy()
}

#[test]
fn redacts_strings_inside_nested_objects_while_preserving_structure() {
    let user = object([
        ("id", 42.0.into()),
        ("name", "okan".into()),
        ("apiKey", openai().into()),
    ]);
    let input = object([
        ("user", user),
        ("active", true.into()),
        ("quota", Value::Null),
    ]);
    let out = sanitize_secrets_deep(&input).unwrap();
    let user = out.get("user").unwrap();
    assert_eq!(user.get("id"), Some(&Value::from(42.0)));
    assert_eq!(text_of(user.get("name")), "okan");
    let key = text_of(user.get("apiKey"));
    assert!(!key.contains(&fake_key("sk-", "abcdefghijklmnopqrstuvwxyz")));
    assert!(key.contains("[REDACTED"));
    assert_eq!(out.get("active"), Some(&Value::from(true)));
    assert_eq!(out.get("quota"), Some(&Value::Null));
}

#[test]
fn walks_arrays_and_redacts_string_elements_in_place() {
    let key = fake_key("sk-", "abcdefghijklmnopqrstuvwxyz999");
    let input = Value::Array(vec![
        "plain text".into(),
        format!("key={key}").into(),
        object([("nested", "Bearer abcdefghijklmnopqrstuvwxyz123".into())]),
        123.0.into(),
        Value::Null,
    ]);
    let out = sanitize_secrets_deep(&input).unwrap();
    let out = out.as_array().unwrap();
    assert_eq!(text_of(out.first()), "plain text");
    assert!(!text_of(out.get(1)).contains(&fake_key("sk-", "abcdefghijklmnopqrstuvwxyz")));
    assert!(text_of(out[2].get("nested")).contains("[REDACTED]"));
    assert_eq!(out[3], Value::from(123.0));
    assert_eq!(out[4], Value::Null);
}

/// The original's `bigint` has no `Value`; the other primitives are here.
#[test]
fn passes_through_primitives_unchanged() {
    for value in [
        Value::from(0.0),
        Value::from(false),
        Value::Null,
        Value::Undefined,
    ] {
        assert_eq!(sanitize_secrets_deep(&value).unwrap(), value);
    }
}

/// An owned value holds no cycle. What is left of the case: the name is redacted, and a value
/// nested far past what a walk can take gives the `RangeError` and no crash.
#[test]
fn tolerates_cyclic_references_without_exploding_the_stack() {
    let name = format!(
        "leaked {}",
        fake_key("sk-", "abcdefghijklmnopqrstuvwxyz1234")
    );
    let node = object([("name", name.into())]);
    let out = sanitize_secrets_deep(&node).unwrap();
    assert!(text_of(out.get("name")).contains("[REDACTED"));

    let mut deep = node;
    for _ in 0..100_000 {
        deep = object([("next", deep)]);
    }
    let error = sanitize_secrets_deep(&deep).map(|_| ()).unwrap_err();
    assert_eq!(error.message, "Maximum call stack size exceeded");
}
