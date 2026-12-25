//! `agents/tools/file-edit.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::json::Value;
use sb_tools::agents::tools::file_edit::FileEditTool;
use support::*;

const INITIAL_CONTENT: &str = "hello world hello\nfoo bar baz\nhello again\n";
const CRLF: &str = "public class A {\r\n    int x = 1;\r\n    int y = 1;\r\n}\r\n";

fn setup() -> TempDir {
    let dir = TempDir::new("file-edit-test-");
    write(&dir.join(&["test.txt"]), INITIAL_CONTENT);
    write(&dir.join(&["crlf.cs"]), CRLF);
    dir
}

async fn edit(project: &str, path: &str, old: &str, new: &str, all: bool) -> ToolExecutionResult {
    let mut members = vec![
        ("path", text(path)),
        ("old_string", text(old)),
        ("new_string", text(new)),
    ];
    if all {
        members.push(("replace_all", Value::Bool(true)));
    }
    call(&FileEditTool, &members, &context(project)).await
}

#[test]
fn performs_a_single_replacement_correctly() {
    let dir = setup();
    let project = dir.0.clone();
    sb_rt::run(async move {
        let result = edit(&project, "test.txt", "foo bar baz", "replaced line", false).await;
        assert_eq!(result.is_error, None);
        assert!(has(&result, "1 replacement"));
    })
    .unwrap();
    let updated = read(&dir.join(&["test.txt"]));
    assert!(updated.contains("replaced line"));
    assert!(!updated.contains("foo bar baz"));
}

#[test]
fn replaces_all_occurrences_when_replace_all_is_true() {
    let dir = setup();
    let project = dir.0.clone();
    sb_rt::run(async move {
        let result = edit(&project, "test.txt", "hello", "hi", true).await;
        assert_eq!(result.is_error, None);
        assert!(has(&result, "3 replacements"));
    })
    .unwrap();
    let updated = read(&dir.join(&["test.txt"]));
    assert!(!updated.contains("hello"));
    assert!(updated.contains("hi world hi"));
    assert!(updated.contains("hi again"));
}

#[test]
fn returns_error_when_old_string_is_not_found() {
    let dir = setup();
    let project = dir.0.clone();
    sb_rt::run(async move {
        let result = edit(&project, "test.txt", "nonexistent string", "x", false).await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "not found"));
    })
    .unwrap();
}

#[test]
fn returns_error_when_old_string_appears_multiple_times_without_replace_all() {
    let dir = setup();
    let project = dir.0.clone();
    sb_rt::run(async move {
        let result = edit(&project, "test.txt", "hello", "hi", false).await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "multiple times"));
    })
    .unwrap();
}

#[test]
fn returns_error_when_old_string_equals_new_string() {
    let dir = setup();
    let project = dir.0.clone();
    sb_rt::run(async move {
        let result = edit(&project, "test.txt", "hello", "hello", false).await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "identical"));
    })
    .unwrap();
}

#[test]
fn returns_error_in_read_only_mode() {
    let dir = setup();
    let project = dir.0.clone();
    sb_rt::run(async move {
        let result = call(
            &FileEditTool,
            &[
                ("path", text("test.txt")),
                ("old_string", text("foo")),
                ("new_string", text("bar")),
            ],
            &read_only(&project),
        )
        .await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "read-only"));
    })
    .unwrap();
}

#[test]
fn returns_error_when_file_is_not_found() {
    let dir = setup();
    let project = dir.0.clone();
    sb_rt::run(async move {
        let result = edit(&project, "missing.txt", "a", "b", false).await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "file not found"));
    })
    .unwrap();
}

#[test]
fn returns_error_when_path_is_empty() {
    let dir = setup();
    let project = dir.0.clone();
    sb_rt::run(async move {
        let result = edit(&project, "", "a", "b", false).await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "required"));
    })
    .unwrap();
}

#[test]
fn returns_error_when_old_string_is_empty() {
    let dir = setup();
    let project = dir.0.clone();
    sb_rt::run(async move {
        let result = edit(&project, "test.txt", "", "b", false).await;
        assert_eq!(result.is_error, Some(true));
        assert!(has(&result, "required"));
    })
    .unwrap();
}

#[test]
fn writes_dollar_replacement_patterns_in_new_string_verbatim() {
    let dir = setup();
    let project = dir.0.clone();
    let new_string = "a $$ b $& c $' d $` e $1 f";
    sb_rt::run(async move {
        let result = edit(&project, "test.txt", "foo bar baz", new_string, false).await;
        assert_eq!(result.is_error, None);
    })
    .unwrap();
    assert_eq!(
        read(&dir.join(&["test.txt"])),
        format!("hello world hello\n{new_string}\nhello again\n")
    );
}

#[test]
fn matches_a_lf_old_string_against_the_file_s_crlf_and_writes_new_string_with_crlf() {
    let dir = setup();
    let project = dir.0.clone();
    sb_rt::run(async move {
        let result = edit(
            &project,
            "crlf.cs",
            "    int x = 1;\n    int y = 1;",
            "    int x = 2;\n    int y = 2;",
            false,
        )
        .await;
        assert_eq!(result.is_error, None);
        assert!(has(&result, "CRLF"));
    })
    .unwrap();
    assert_eq!(
        read(&dir.join(&["crlf.cs"])),
        "public class A {\r\n    int x = 2;\r\n    int y = 2;\r\n}\r\n"
    );
}

#[test]
fn does_the_same_under_replace_all() {
    let dir = setup();
    let project = dir.0.clone();
    sb_rt::run(async move {
        let result = edit(&project, "crlf.cs", "1;\n", "3;\n", true).await;
        assert!(has(&result, "2 replacements"));
    })
    .unwrap();
    assert_eq!(
        read(&dir.join(&["crlf.cs"])),
        "public class A {\r\n    int x = 3;\r\n    int y = 3;\r\n}\r\n"
    );
}

#[test]
fn still_reports_a_real_miss_and_leaves_an_lf_file_s_own_matches_alone() {
    let dir = setup();
    let project = dir.0.clone();
    let crlf = dir.join(&["crlf.cs"]);
    let plain = dir.join(&["test.txt"]);
    sb_rt::run(async move {
        let miss = edit(
            &project,
            "crlf.cs",
            "    int x = 1;\n    int z = 1;",
            "x",
            false,
        )
        .await;
        assert_eq!(miss.is_error, Some(true));
        assert!(has(&miss, "old_string not found"));
        assert_eq!(read(&crlf), CRLF);

        let lf = edit(&project, "test.txt", "foo bar baz\nhello", "a\nb", false).await;
        assert!(!has(&lf, "CRLF"));
        assert_eq!(read(&plain), "hello world hello\na\nb again\n");
    })
    .unwrap();
}
