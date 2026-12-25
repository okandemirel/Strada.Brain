//! `src/agents/tools/search-glob-cost.test.ts`

#![allow(clippy::unwrap_used)]

mod common;
mod misc_support;

use std::time::{Duration, Instant};

use common::text;
use misc_support::{Reply, call, context, matches, project, write};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_js::json::Value;
use sb_tools::agents::tools::search::{GlobSearchTool, GrepSearchTool};

/// 100 C# files, 20 under each of five feature folders, named round-robin from `stems`.
fn unity_tree(stems: &[&str]) -> (sb_replay::TempDir, String) {
    let (dir, root) = project();
    let features = ["Combat", "Player", "Enemy", "UI", "Persistence"];
    for (d, feature) in features.iter().enumerate() {
        for i in 0..20 {
            let n = d * 20 + i;
            let stem = stems[(d + i) % stems.len()];
            write(
                &root,
                &format!("Assets/Scripts/{feature}/{stem}{n}.cs"),
                format!("class C{n} {{}}\n"),
            );
        }
    }
    (dir, root)
}

fn ordinary() -> (sb_replay::TempDir, String) {
    unity_tree(&[
        "DamageCalculatorSystem",
        "PlayerMovementController",
        "EnemySpawnerService",
        "InventoryViewModel",
        "SaveGameService",
    ])
}

fn long_names() -> (sb_replay::TempDir, String) {
    unity_tree(&[
        "LevelProgressionPersistenceServiceIntegrationTests",
        "ProjectileCollisionHandlerSystemPlayModeTests",
    ])
}

fn timed(
    root: &str,
    tool: impl ITool + 'static,
    input: Vec<(&'static str, Value)>,
) -> (Reply, Duration) {
    let context = context(root);
    sb_rt::run(async move {
        let started = Instant::now();
        let result = call(&tool, input, context).await;
        (result, started.elapsed())
    })
    .unwrap()
}

fn glob(root: &str, pattern: &str) -> (Reply, Duration) {
    timed(root, GlobSearchTool, vec![("pattern", text(pattern))])
}

fn grep(root: &str, file_pattern: &str) -> (Reply, Duration) {
    let input = vec![
        ("pattern", text("class")),
        ("file_pattern", text(file_pattern)),
    ];
    timed(root, GrepSearchTool::default(), input)
}

/// The patterns glob would backtrack on for seconds, and what the refusal says of each.
fn backtracking(index: usize) -> (String, &'static str) {
    const PARENT: &str = r"must not contain '\.\.' or absolute paths";
    match index {
        0 => (
            "**/*?*?*?*?*?*?*?*?#".to_owned(),
            r"segment '\*\?\*\?\*\?\*\?\*\?\*\?\*\?\*\?#' holds 8 '\*' wildcards",
        ),
        1 => ("**/+(?|??)#".to_owned(), "extglob"),
        2 => (
            format!("**/*?*?*?#{}", "{a},b}".repeat(10)),
            r"expands to more than 64 \{a,b\} alternatives",
        ),
        3 => ("**/{+,@}(?|??|???)#".to_owned(), "extglob"),
        4 => ("**/+{,}(?|??)#".to_owned(), "extglob"),
        5 => (format!("{}*.{{cs,x}}", r"**/.\./a/b/".repeat(12)), PARENT),
        6 => (format!("{}**/*.cs", r"**/[\.]./".repeat(4)), PARENT),
        _ => (format!("{}**/*.cs", "**/[.][.]/".repeat(4)), PARENT),
    }
}

/// `glob_search refuses %j without walking the tree, saying why`
fn glob_search_refuses(index: usize) {
    let (_dir, root) = ordinary();
    let (pattern, why) = backtracking(index);
    let (result, took) = glob(&root, &pattern);
    assert!(matches(&result.content, why), "{}", result.content);
    assert!(matches(&result.content, "^Error: pattern "));
    assert!(result.failed());
    assert!(took < Duration::from_millis(250), "{took:?}");
}

/// `grep_search refuses file_pattern %j without walking the tree, saying why`
fn grep_search_refuses(index: usize) {
    let (_dir, root) = ordinary();
    let (pattern, why) = backtracking(index);
    let (result, took) = grep(&root, &pattern);
    assert!(matches(&result.content, why), "{}", result.content);
    assert!(matches(&result.content, "^Error: file_pattern "));
    assert!(result.failed());
    assert!(took < Duration::from_millis(250), "{took:?}");
}

macro_rules! refusals {
    ($($index:literal $glob:ident $grep:ident;)*) => {$(
        #[test]
        fn $glob() {
            glob_search_refuses($index);
        }

        #[test]
        fn $grep() {
            grep_search_refuses($index);
        }
    )*};
}

refusals! {
    0 glob_search_refuses_eight_stars_in_one_segment_without_walking_the_tree_saying_why
      grep_search_refuses_file_pattern_eight_stars_in_one_segment_without_walking_the_tree_saying_why;
    1 glob_search_refuses_an_extglob_without_walking_the_tree_saying_why
      grep_search_refuses_file_pattern_an_extglob_without_walking_the_tree_saying_why;
    2 glob_search_refuses_too_many_brace_alternatives_without_walking_the_tree_saying_why
      grep_search_refuses_file_pattern_too_many_brace_alternatives_without_walking_the_tree_saying_why;
    3 glob_search_refuses_an_extglob_assembled_from_braces_without_walking_the_tree_saying_why
      grep_search_refuses_file_pattern_an_extglob_assembled_from_braces_without_walking_the_tree_saying_why;
    4 glob_search_refuses_an_extglob_around_an_empty_brace_without_walking_the_tree_saying_why
      grep_search_refuses_file_pattern_an_extglob_around_an_empty_brace_without_walking_the_tree_saying_why;
    5 glob_search_refuses_repeated_escaped_parents_without_walking_the_tree_saying_why
      grep_search_refuses_file_pattern_repeated_escaped_parents_without_walking_the_tree_saying_why;
    6 glob_search_refuses_repeated_escaped_class_parents_without_walking_the_tree_saying_why
      grep_search_refuses_file_pattern_repeated_escaped_class_parents_without_walking_the_tree_saying_why;
    7 glob_search_refuses_repeated_two_class_parents_without_walking_the_tree_saying_why
      grep_search_refuses_file_pattern_repeated_two_class_parents_without_walking_the_tree_saying_why;
}

/// `refuses %j, just past the limits, in both tools`
fn refuses_just_past_the_limits(pattern: &str) {
    let (_dir, root) = ordinary();
    assert!(glob(&root, pattern).0.failed());
    assert!(grep(&root, pattern).0.failed());
}

fn numbered(count: usize) -> String {
    let parts: Vec<String> = (0..count).map(|i| format!("*?*?#{i}")).collect();
    format!("**/{{{}}}", parts.join(","))
}

#[test]
fn refuses_four_stars_just_past_the_limits_in_both_tools() {
    refuses_just_past_the_limits("**/*?*?*?*?#");
}

#[test]
fn refuses_multi_star_segments_just_past_the_limits_in_both_tools() {
    refuses_just_past_the_limits("Assets/**/*?*?*?#/*?*?#");
}

#[test]
fn refuses_nine_two_star_alternatives_just_past_the_limits_in_both_tools() {
    refuses_just_past_the_limits(&numbered(9));
}

#[test]
fn refuses_a_brace_doubled_three_star_segment_just_past_the_limits_in_both_tools() {
    refuses_just_past_the_limits("**/*?*?*?#{a},b}");
}

/// `runs the costliest accepted glob %j within a bound`
fn runs_within_a_bound(pattern: &str) {
    for (_dir, root) in [ordinary(), long_names()] {
        let (globbed, took) = glob(&root, pattern);
        assert!(matches(&globbed.content, "^No files found"));
        assert!(took < Duration::from_millis(1_000), "{took:?}");

        let (grepped, took) = grep(&root, pattern);
        assert!(matches(
            &grepped.content,
            "^No (files were searched|matches found)"
        ));
        assert!(took < Duration::from_millis(1_000), "{took:?}");
    }
}

#[test]
fn runs_the_costliest_accepted_glob_of_one_three_star_segment_within_a_bound() {
    runs_within_a_bound("**/*?*?*?#");
}

#[test]
fn runs_the_costliest_accepted_glob_of_eight_two_star_alternatives_within_a_bound() {
    runs_within_a_bound(&numbered(8));
}

#[test]
fn still_answers_ordinary_multi_wildcard_patterns() {
    let (_dir, root) = ordinary();
    let systems = glob(&root, "**/*Damage*System*.cs").0;
    assert!(matches(&systems.content, r"^Found 20 file\(s\)"));
    assert!(
        systems
            .content
            .contains("Assets/Scripts/Combat/DamageCalculatorSystem0.cs")
    );

    let either = glob(&root, "Assets/**/*{Player,Enemy}*.cs").0;
    assert!(matches(&either.content, r"^Found 40 file\(s\)"));

    let grepped = grep(&root, "Assets/Scripts/UI/*Inventory*.cs").0;
    assert!(matches(&grepped.content, r"^Found 4 match\(es\)"));
}
