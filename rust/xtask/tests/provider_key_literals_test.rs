//! `src/tests/provider-key-literals.test.ts`: no publishable file holds plain text that a
//! provider key pattern matches. The patterns are the sanitizer's own.
//!
//! Detector for docs/contracts/provider-key-literals.md, rule no-provider-key-literal.

#![allow(clippy::unwrap_used)]

use sb_log::secret_patterns::{SecretPattern, default_secret_patterns};
use sb_testkit::tests::helpers::fake_key::fake_key;
use sb_testkit::tests::helpers::local_fixtures::repo_root;
use sb_testkit::tests::helpers::publishable_files::{publishable_files, read_publishable_text};

/// A key a provider issues.
const PROVIDER_KEY_PATTERNS: [&str; 15] = [
    "openai_project_key",
    "openai_api_key",
    "opencode_api_key",
    "anthropic_api_key",
    "github_token",
    "github_pat",
    "slack_token",
    "slack_webhook",
    "aws_access_key",
    "groq_api_key",
    "gcp_api_key",
    "azure_key",
    "discord_token",
    "telegram_token",
    "whatsapp_token",
];

/// Generic shapes, not a vendor's key.
const NOT_PROVIDER_KEY_PATTERNS: [&str; 12] = [
    "firebase_private_key_id",
    "firebase_client_email",
    "jwt_token",
    "bearer_token",
    "basic_auth",
    "database_url",
    "aws_secret_key",
    "private_key",
    "connection_password",
    "api_key",
    "env_value",
    "secret_value",
];

/// `file:line pattern_name` for every line a pattern matches. Never the matched text.
fn provider_key_findings(file: &str, text: &str, patterns: &[SecretPattern]) -> Vec<String> {
    let mut patterns = patterns.to_vec();
    let mut findings = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        let line: Vec<u16> = line.encode_utf16().collect();
        for p in &mut patterns {
            p.pattern.last_index = 0;
            if p.pattern.test(&line) {
                findings.push(format!("{file}:{} {}", i + 1, p.name));
            }
        }
    }
    findings
}

fn provider_patterns() -> Vec<SecretPattern> {
    default_secret_patterns()
        .iter()
        .filter(|p| PROVIDER_KEY_PATTERNS.contains(&p.name.as_str()))
        .cloned()
        .collect()
}

fn sorted(mut names: Vec<&str>) -> Vec<&str> {
    names.sort_unstable();
    names
}

#[test]
fn classifies_every_sanitizer_pattern_as_a_provider_key_or_not_once_by_a_name_that_exists() {
    let names: Vec<&str> = default_secret_patterns()
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    let classified: Vec<&str> = PROVIDER_KEY_PATTERNS
        .iter()
        .chain(&NOT_PROVIDER_KEY_PATTERNS)
        .copied()
        .collect();
    let missing: Vec<&&str> = names.iter().filter(|n| !classified.contains(n)).collect();
    assert!(
        missing.is_empty(),
        "a new pattern: classify it: {missing:?}"
    );
    let gone: Vec<&&str> = classified.iter().filter(|n| !names.contains(n)).collect();
    assert!(
        gone.is_empty(),
        "a classified name that no longer exists: {gone:?}"
    );
    let mut twice = sorted(classified.clone());
    twice.dedup();
    assert_eq!(twice.len(), classified.len(), "a name classified twice");
    let patterns = provider_patterns();
    assert_eq!(
        sorted(patterns.iter().map(|p| p.name.as_str()).collect()),
        sorted(PROVIDER_KEY_PATTERNS.to_vec())
    );
}

fn built() -> String {
    fake_key("sk-", "abcdefghijklmnopqrstuvwxyz0123456789")
}

#[test]
fn finds_a_key_written_whole_and_passes_the_same_key_built_with_fake_key() {
    let written = format!("const a = 1;\nconst key = \"{}\";\n", built());
    assert_eq!(
        provider_key_findings("x.rs", &written, &provider_patterns()),
        ["x.rs:2 openai_api_key"]
    );
    let source = "let key = fake_key(\"sk-\", \"abcdefghijklmnopqrstuvwxyz0123456789\");\n";
    assert!(provider_key_findings("x.rs", source, &provider_patterns()).is_empty());
}

#[test]
fn finds_a_key_inside_a_packed_file() {
    let folder = sb_replay::TempDir::new().unwrap();
    let packed =
        zstd::stream::encode_all(format!("{{\n\"key\":\"{}\"}}\n", built()).as_bytes(), 0).unwrap();
    std::fs::write(
        std::path::Path::new(&folder.path()).join("cases.json.zst"),
        packed,
    )
    .unwrap();
    let root = folder.path().to_string();
    let text = read_publishable_text("cases.json.zst", &root)
        .unwrap()
        .unwrap();
    assert_eq!(
        provider_key_findings("cases.json.zst", &text, &provider_patterns()),
        ["cases.json.zst:2 openai_api_key"]
    );
}

#[test]
fn no_publishable_file_holds_a_line_a_provider_key_pattern_matches() {
    let root = repo_root();
    let files =
        publishable_files(&root).expect("git ls-files failed: the guard cannot see the repository");
    let patterns = provider_patterns();
    let mut findings = Vec::new();
    for file in &files {
        if let Some(text) = read_publishable_text(file, &root).unwrap() {
            findings.extend(provider_key_findings(file, &text, &patterns));
        }
    }
    assert!(
        findings.is_empty(),
        "provider-shaped keys in plain text; build a fake one with fake_key():\n{}",
        findings.join("\n")
    );
}
