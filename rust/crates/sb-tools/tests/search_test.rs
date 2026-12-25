//! `src/agents/tools/search.test.ts`
//!
//! The original mocks glob, the path guard and the file system; here each case stages the same
//! answers on a real folder.

#![allow(clippy::unwrap_used)]

mod common;
mod misc_support;

use common::text;
use misc_support::{Reply, call, context, matches, matches_with, project, write};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::Value;
use sb_tools::agents::tools::search::{
    GlobSearchTool, GrepSearchTool, ListDirectoryTool, to_reported_path,
};

fn files(list: &[(&str, &str)]) -> (sb_replay::TempDir, String) {
    let (dir, root) = project();
    for (name, body) in list {
        write(&root, name, body);
    }
    (dir, root)
}

fn on(root: &str, tool: impl ITool + 'static, input: Vec<(&'static str, Value)>) -> Reply {
    let context = context(root);
    sb_rt::run(async move { call(&tool, input, context).await }).unwrap()
}

fn glob(root: &str, pattern: &str) -> Reply {
    on(root, GlobSearchTool, vec![("pattern", text(pattern))])
}

fn grep(root: &str, pattern: &str) -> Reply {
    on(
        root,
        GrepSearchTool::default(),
        vec![("pattern", text(pattern))],
    )
}

fn list(root: &str, path: &str) -> Reply {
    on(root, ListDirectoryTool, vec![("path", text(path))])
}

// ── GlobSearchTool ────────────────────────────────────────────────────────────

#[test]
fn returns_matching_files() {
    let (_dir, root) = files(&[("Assets/Script.cs", ""), ("Assets/Player.cs", "")]);
    let result = glob(&root, "**/*.cs");
    assert!(result.content.contains("2 file(s)"));
    assert!(result.content.contains("Script.cs"));
}

#[test]
fn glob_search_returns_error_when_pattern_is_empty() {
    let (_dir, root) = files(&[]);
    let result = glob(&root, "");
    assert!(result.failed());
    assert!(result.content.contains("required"));
}

#[test]
fn reports_when_no_files_found() {
    let (_dir, root) = files(&[]);
    assert!(glob(&root, "**/*.xyz").content.contains("No files found"));
}

#[test]
fn truncates_results_over_50() {
    let (_dir, root) = files(&[]);
    for i in 0..60 {
        write(&root, &format!("file{i}.cs"), "");
    }
    let result = glob(&root, "**/*.cs");
    assert!(result.content.contains("60 file(s)"));
    assert!(result.content.contains("10 more"));
}

// ── GrepSearchTool ────────────────────────────────────────────────────────────

#[test]
fn grep_search_returns_error_when_pattern_is_empty() {
    let (_dir, root) = files(&[]);
    assert!(grep(&root, "").failed());
}

#[test]
fn returns_error_for_pattern_exceeding_500_chars() {
    let (_dir, root) = files(&[]);
    let result = grep(&root, &"a".repeat(501));
    assert!(result.failed());
    assert!(result.content.contains("too long"));
}

#[test]
fn returns_error_for_invalid_regex() {
    let (_dir, root) = files(&[]);
    let result = grep(&root, "[invalid");
    assert!(result.failed());
    assert!(result.content.contains("invalid regex"));
}

#[test]
fn finds_matches_in_files() {
    let (_dir, root) = files(&[("test.cs", "class Player {}\nclass Enemy {}")]);
    let result = grep(&root, "class \\w+");
    assert!(result.content.contains("match"));
    assert!(result.content.contains("class Player"));
}

#[test]
fn reports_no_matches() {
    let (_dir, root) = files(&[("test.cs", "no match here")]);
    assert!(grep(&root, "nonexistent").content.contains("No matches"));
}

#[test]
fn does_not_open_files_larger_than_1mb_and_says_so_instead_of_claiming_no_matches() {
    let (_dir, root) = files(&[]);
    // It holds the text searched for, so an opened file would change the answer.
    write(
        &root,
        "big.cs",
        "anything\n".repeat(2 * 1024 * 1024 / 9 + 1),
    );
    let result = grep(&root, "anything");
    assert!(matches(
        &result.content,
        "^No files were searched for pattern: anything"
    ));
    assert!(matches(
        &result.content,
        r"1 file\(s\) over the 1MB grep limit were NOT searched: big\.cs"
    ));
}

#[test]
fn names_a_skipped_oversized_scene_next_to_a_miss_in_the_files_it_did_search() {
    let (_dir, root) = files(&[("Assets/Small.unity", "m_Script: {fileID: 0}")]);
    write(
        &root,
        "Assets/Big.unity",
        "a1b2c3\n".repeat(3 * 1024 * 1024 / 7),
    );
    let result = on(
        &root,
        GrepSearchTool::default(),
        vec![
            ("pattern", text("a1b2c3")),
            ("file_pattern", text("**/*.unity")),
        ],
    );
    assert!(
        result
            .content
            .contains("No matches found for pattern: a1b2c3 in the 1 file(s) searched.")
    );
    assert!(matches(
        &result.content,
        r"1 file\(s\) over the 1MB grep limit were NOT searched: Assets/Big\.unity"
    ));
}

/// The unreadable file is a link to nothing inside the project (a refusal of the file's mode
/// would not hold for root), the refused one a link out of it.
#[cfg(unix)]
#[test]
fn names_files_that_failed_to_read_or_that_the_path_guard_refused_next_to_found_matches_too() {
    let (_dir, base) = files(&[("outside.txt", "class Hit {}")]);
    let root = format!("{base}/project");
    write(&root, "A.cs", "class Hit {}");
    std::os::unix::fs::symlink(format!("{root}/gone"), format!("{root}/Locked.cs")).unwrap();
    std::os::unix::fs::symlink(format!("{base}/outside.txt"), format!("{root}/Linked.cs")).unwrap();
    let result = grep(&root, "class Hit");
    assert!(result.content.contains("Found 1 match(es)"));
    assert!(matches(
        &result.content,
        r"1 file\(s\) could not be read and were NOT searched: Locked\.cs"
    ));
    assert!(matches(
        &result.content,
        r"1 file\(s\) were NOT searched because the path guard refused them: Linked\.cs"
    ));
}

#[test]
fn says_the_scan_stopped_when_the_match_cap_is_reached() {
    let (_dir, root) = files(&[]);
    for i in 0..60 {
        write(
            &root,
            &format!("Caller{i}.cs"),
            "EventBus.Publish(a);\nEventBus.Publish(b);\nEventBus.Publish(c);",
        );
    }
    let result = grep(&root, "EventBus\\.Publish");
    assert!(result.content.contains("Found 20 match(es)"));
    assert!(matches_with(&result.content, "limit reached", "i"));
    assert!(matches(
        &result.content,
        "scanning stopped after 7 of 60 files"
    ));
}

#[test]
fn says_when_every_globbed_file_was_skipped_by_the_extension_filter() {
    let (_dir, root) = files(&[
        ("Assets/Red.mat", "guid: deadbeef"),
        ("Assets/Blue.mat", "guid: deadbeef"),
    ]);
    let result = on(
        &root,
        GrepSearchTool::default(),
        vec![
            ("pattern", text("deadbeef")),
            ("file_pattern", text("**/*.mat")),
        ],
    );
    assert!(matches(&result.content, "No files were searched"));
    assert!(matches(
        &result.content,
        r"2 of 2 file\(s\) matching '\*\*/\*\.mat' were NOT searched"
    ));
    assert!(result.content.contains(".cs"));
    assert!(!matches(
        &result.content,
        "^No matches found for pattern: deadbeef$"
    ));
}

#[test]
fn names_the_skipped_files_next_to_a_genuine_miss() {
    let (_dir, root) = files(&[
        ("Player.cs", "nothing here"),
        ("Player.controller", "nothing here"),
    ]);
    let result = grep(&root, "deadbeef");
    assert!(
        result
            .content
            .contains("No matches found for pattern: deadbeef in the 1 file(s) searched")
    );
    assert!(matches(
        &result.content,
        r"1 of 2 file\(s\) matching '\*\*/\*' were NOT searched"
    ));
}

#[test]
fn reports_an_exact_count_as_exact_when_the_cap_is_not_reached() {
    let (_dir, root) = files(&[
        ("a.cs", "x\nEventBus.Publish(a);"),
        ("b.cs", "x\nEventBus.Publish(a);"),
    ]);
    let result = grep(&root, "EventBus\\.Publish");
    assert!(result.content.contains("Found 2 match(es)"));
    assert!(!matches_with(&result.content, "limit reached", "i"));
}

// ── ListDirectoryTool ─────────────────────────────────────────────────────────

#[test]
fn lists_directory_contents_sorted_dirs_first() {
    let (_dir, root) = files(&[]);
    write(&root, "file.cs", "x".repeat(1024));
    std::fs::create_dir(format!("{root}/Scripts")).unwrap();
    let result = list(&root, ".");
    assert!(result.content.contains("[DIR]  Scripts/"));
    assert!(result.content.contains("[FILE] file.cs"));
    let dir = result.content.find("[DIR]").unwrap();
    let file = result.content.find("[FILE]").unwrap();
    assert!(dir < file);
}

#[test]
fn reports_empty_directory() {
    let (_dir, root) = files(&[]);
    assert!(list(&root, ".").content.contains("empty"));
}

#[test]
fn returns_error_when_path_validation_fails() {
    let (_dir, root) = files(&[]);
    assert!(list(&root, "../escape").failed());
}

#[test]
fn returns_error_for_non_existent_directory() {
    let (_dir, root) = files(&[]);
    let result = list(&root, "missing");
    assert!(result.failed());
    assert!(result.content.contains("not found"));
}

// ── Paths the search tools report ─────────────────────────────────────────────

#[test]
fn uses_forward_slashes_for_a_windows_match() {
    let native = ["Assets", "Scripts", "Player.cs"].join("\\");
    assert_eq!(to_reported_path(&native, '\\'), "Assets/Scripts/Player.cs");
}

#[test]
fn leaves_a_posix_match_alone_backslash_in_a_file_name_included() {
    assert_eq!(
        to_reported_path("Assets/Scripts/Player.cs", '/'),
        "Assets/Scripts/Player.cs"
    );
    let odd = "Assets/odd\\name.cs";
    assert_eq!(to_reported_path(odd, '/'), odd);
}
