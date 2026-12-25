//! `agents/tool-failure-archive.test.ts`.

#![allow(clippy::unwrap_used)]

use std::collections::HashSet;
use std::path::Path;

use sb_js::{JsString, json, path};
use sb_learning::agents::tool_failure_archive::*;
use sb_log::runtime_paths::Env;
use sb_replay::TempDir;

/// 2026-09-08T10:00:00.000Z.
const SEP_8: f64 = 1_788_861_600_000.0;
/// 2026-10-08T10:00:00.000Z.
const OCT_8: f64 = 1_791_453_600_000.0;

fn failure(tool: &str, input: &str, content: &str, at: Option<f64>) -> ArchivedToolFailure {
    ArchivedToolFailure {
        tool: tool.to_owned(),
        chat_id: "c".to_owned(),
        input: Some(json::parse(input).unwrap()),
        content: content.into(),
        at,
    }
}

/// A key-shaped string that is not written out here.
fn fake_key(prefix: &str, rest: &str) -> String {
    format!("{prefix}{rest}")
}

fn archive(failure: &ArchivedToolFailure, root: &str) -> Option<String> {
    archive_tool_failure(failure, root).unwrap()
}

fn read(file: Option<String>) -> String {
    std::fs::read_to_string(file.unwrap()).unwrap()
}

fn root_of(dir: &TempDir) -> String {
    dir.join("archive")
}

fn env(pairs: &[(&str, &str)]) -> Env {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[test]
fn writes_the_whole_result_with_the_tool_chat_and_input_under_root_day() {
    let dir = TempDir::new().unwrap();
    let root = root_of(&dir);
    let content = format!(
        "{{\"status\":\"failed\",\"reason\":\"Headless compile failed with 37 error(s)\"}}\n{}",
        "x".repeat(20_000)
    );
    let mut given = failure(
        "unity_verify_change",
        r#"{"runTests":false,"scope":"Assets/Scenes"}"#,
        &content,
        // 2026-09-08T11:22:33.456Z
        Some(1_788_866_553_456.0),
    );
    given.chat_id = "cli-local".to_owned();
    let file = archive(&given, &root);
    assert_eq!(
        file.as_deref(),
        Some(path::join(&[&root, "2026-09-08", "112233-456-unity_verify_change.txt"]).as_str())
    );
    let text = read(file);
    assert!(text.contains("tool: unity_verify_change"));
    assert!(text.contains("chatId: cli-local"));
    assert!(text.contains(r#""scope": "Assets/Scenes""#));
    assert!(text.contains(&content));
    assert!(text.contains(&format!(
        "== result ({} chars) ==",
        content.encode_utf16().count()
    )));
}

#[test]
fn caps_the_echoed_input_never_the_result() {
    let dir = TempDir::new().unwrap();
    let input = format!(r#"{{"content":"{}"}}"#, "y".repeat(10_000));
    let given = failure("file_write", &input, "Error: refused", None);
    let text = read(archive(&given, &root_of(&dir)));
    assert!(text.contains("more chars)"));
    assert!(text.contains("Error: refused"));
}

#[test]
fn returns_undefined_instead_of_throwing_when_the_root_cannot_be_created() {
    let dir = TempDir::new().unwrap();
    let blocker = dir.join("file-not-dir");
    std::fs::write(&blocker, "").unwrap();
    let given = failure("t", "{}", "x", None);
    assert_eq!(archive(&given, &path::join(&[&blocker, "sub"])), None);
}

#[test]
fn lives_under_strada_home_strada_tool_failures_under_the_temp_root_while_vitest_runs_or_where_strada_tool_failure_dir_says()
 {
    assert_eq!(
        tool_failure_archive_root(&env(&[("STRADA_HOME", "/h")])),
        path::join(&["/h", ".strada", "tool-failures"])
    );
    assert!(
        !Path::new(&tool_failure_archive_root(&env(&[(
            "STRADA_HOME",
            "/definitely/not/there"
        )])))
        .exists()
    );
    // `os.tmpdir()`.
    let tmp = ["TMPDIR", "TMP", "TEMP"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_else(|| "/tmp".to_owned());
    let under_vitest = path::join(&[&tmp, "strada-tool-failures"]);
    assert_eq!(
        tool_failure_archive_root(&env(&[("VITEST", "true")])),
        under_vitest
    );
    assert_eq!(
        tool_failure_archive_root(&env(&[
            ("VITEST", "true"),
            ("STRADA_TOOL_FAILURE_DIR", "/x")
        ])),
        "/x"
    );
}

#[test]
fn redacts_credentials_in_both_the_input_and_the_result() {
    let dir = TempDir::new().unwrap();
    let key = fake_key("sk-ant-api03-", "SECRETSECRETSECRETSECRET");
    let input = format!(r#"{{"command":"curl -H 'Authorization: Bearer {key}'"}}"#);
    let given = failure(
        "shell_exec",
        &input,
        &format!("Error: 401 for key {key}"),
        None,
    );
    let text = read(archive(&given, &root_of(&dir)));
    assert!(!text.contains("SECRETSECRET"));
    assert!(text.contains("[REDACTED]"));
}

#[test]
fn stops_writing_after_archive_day_cap_files_in_a_day_and_says_so_by_returning_undefined() {
    let dir = TempDir::new().unwrap();
    let root = root_of(&dir);
    let day = path::join(&[&root, "2026-09-08"]);
    std::fs::create_dir_all(&day).unwrap();
    for i in 0..ARCHIVE_DAY_CAP {
        std::fs::write(path::join(&[&day, &format!("f{i}.txt")]), "").unwrap();
    }
    assert_eq!(archive(&failure("t", "{}", "x", Some(SEP_8)), &root), None);
    assert_eq!(std::fs::read_dir(&day).unwrap().count(), ARCHIVE_DAY_CAP);
}

fn exists(root: &str, day: &str) -> bool {
    Path::new(&path::join(&[root, day])).exists()
}

fn make_day(root: &str, day: &str) {
    std::fs::create_dir_all(path::join(&[root, day])).unwrap();
}

#[test]
fn removes_day_directories_older_than_archive_keep_days_when_it_first_archives() {
    let dir = TempDir::new().unwrap();
    let root = root_of(&dir);
    make_day(&root, "2026-01-01");
    make_day(&root, "2026-09-07");
    assert!(archive(&failure("t", "{}", "x", Some(SEP_8)), &root).is_some());
    assert!(!exists(&root, "2026-01-01"));
    assert!(exists(&root, "2026-09-07"));
}

#[test]
fn keeps_pruning_as_the_days_pass_in_one_process_codex_review_2026_09_09_september_stayed_after_october()
 {
    let dir = TempDir::new().unwrap();
    let root = root_of(&dir);
    make_day(&root, "2026-08-01");
    assert!(archive(&failure("t", "{}", "x", Some(SEP_8)), &root).is_some());
    assert!(!exists(&root, "2026-08-01"));
    assert!(exists(&root, "2026-09-08"));
    assert!(archive(&failure("t", "{}", "x", Some(OCT_8)), &root).is_some());
    assert!(!exists(&root, "2026-09-08"));
    assert!(exists(&root, "2026-10-08"));
}

#[test]
fn never_overwrites_five_failures_of_one_tool_in_the_same_millisecond_leave_five_files() {
    // The same millisecond, pinned.
    sb_learning::test_hooks::set_now(Some(SEP_8));
    let dir = TempDir::new().unwrap();
    let root = root_of(&dir);
    let files: HashSet<String> = (0..5)
        .map(|i| {
            let input = format!(r#"{{"path":"p{i}"}}"#);
            let given = failure("file_read", &input, &format!("refused {i}"), None);
            archive(&given, &root).unwrap()
        })
        .collect();
    assert_eq!(files.len(), 5);
    assert!(files.iter().all(|f| Path::new(f).exists()));
}

#[test]
fn redacts_with_the_loggers_pattern_set_before_any_cut_and_never_truncates_the_result() {
    let dir = TempDir::new().unwrap();
    let body = fake_key("EAA", "AAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW");
    let key = format!(
        "-----BEGIN {kind} KEY-----\nb3BlbnNzaC1rZXktdj{body}\n-----END {kind} KEY-----",
        kind = "OPENSSH PRIVATE"
    );
    let long = format!(
        "{} password=hunter2secret {}",
        "y".repeat(12_000),
        "z".repeat(12_000)
    );
    // The key sits across the 4000-char cut of the input text.
    let command = format!(
        "{} {}",
        "x".repeat(3_976),
        fake_key("sk-ant-api03-", "SECRETSECRETSECRETSECRET")
    );
    let given = failure(
        "shell_exec",
        &format!(r#"{{"command":"{command}"}}"#),
        &JsString::from(format!("{key}\n{long}")).to_string_lossy(),
        None,
    );
    let text = read(archive(&given, &root_of(&dir)));
    assert!(!text.contains("b3BlbnNzaC1rZXktdjEAAAAA"));
    assert!(!text.contains("hunter2secret"));
    assert!(!text.contains("SECRETSECRET"));
    assert!(!text.contains("sk-ant"));
    assert!(text.contains(&"y".repeat(12_000)));
    assert!(text.contains(&"z".repeat(12_000)));
}
