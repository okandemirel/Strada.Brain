//! `src/rag/file-pattern.test.ts`. Its last case but one reads the lockfile of the original
//! and has no counterpart.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use sb_js::glob::{Glob, Platform, glob};
use sb_replay::TempDir;
use sb_retrieval::rag::file_pattern::{
    FilePatternError, FilePatternFilter, FilterOptions, MAX_FILE_PATTERN_LENGTH,
    create_file_pattern_filter, file_pattern_problem, glob_pattern_problem,
    pretend_case_insensitive_platform,
};

const ROOT: &str = "/proj";

fn at(rel: &str) -> String {
    format!("{ROOT}/{rel}")
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn filter_in(pattern: &str, root: &str, nocase: Option<bool>) -> FilePatternFilter {
    create_file_pattern_filter(&units(pattern), &[root], FilterOptions { nocase }).unwrap()
}

fn filter(pattern: &str) -> FilePatternFilter {
    filter_in(pattern, ROOT, None)
}

fn refusal(pattern: &str) -> String {
    match create_file_pattern_filter(&units(pattern), &[ROOT], FilterOptions::default()) {
        Err(FilePatternError::Refused(message)) => message,
        Err(other) => panic!("{pattern}: {other}"),
        Ok(_) => panic!("{pattern} was taken"),
    }
}

fn problem(pattern: &str) -> String {
    file_pattern_problem(&units(pattern), None).unwrap()
}

#[test]
fn decides_an_adversarial_glob_on_an_adversarial_path_in_bounded_time() {
    let in_scope = filter("**/*a*a*a*a*a*a*a*b");
    let path = at(&format!("Assets/{}", "a".repeat(40)));
    let started = Instant::now();
    let verdict = in_scope.matches(&path);
    let elapsed = started.elapsed();
    assert!(!verdict);
    assert!(elapsed < Duration::from_millis(250), "{elapsed:?}");
    assert!(in_scope.matches(&format!("{path}b")));
}

#[test]
fn keeps_a_whole_store_scan_of_adversarial_paths_bounded() {
    let in_scope = filter("{**/*a*a*a*a*a*a*b,*a*a*a*a*a*a*a*c}/**");
    let a = "a".repeat(24);
    let paths: Vec<String> = (0..1_000).map(|i| at(&format!("{a}/{a}{i}.cs"))).collect();
    let started = Instant::now();
    for path in &paths {
        assert!(!in_scope.matches(path));
    }
    assert!(started.elapsed() < Duration::from_millis(1_000));
}

#[test]
fn refuses_patterns_past_its_size_limits_instead_of_matching_them() {
    let too_long = format!("**/{}", "a".repeat(MAX_FILE_PATTERN_LENGTH));
    assert!(problem(&too_long).contains("too long"));
    assert!(refusal(&too_long).contains("too long"));

    let brace_bomb = "{a,b}".repeat(12);
    assert!(problem(&brace_bomb).contains("alternatives"));
    assert!(refusal(&brace_bomb).contains("alternatives"));

    assert!(problem("**/+(a|aa)b").contains("extglob"));
    assert!(problem("**/{+,@}(a|aa)b").contains("extglob"));
    assert!(refusal("**/{+,@}(a|aa)b").contains("extglob"));
    assert!(file_pattern_problem(&units("**/*.{cs,shader}"), None).is_none());
}

#[test]
fn selects_the_files_grep_search_s_glob_selects_for_the_pattern_and_the_files_under_it() {
    let patterns = [
        "**/Combat/**",
        "Assets/**/*.cs",
        "Assets/Scripts/Combat",
        "Assets/Scripts/Combat/",
        "**/*.cs",
        "*.cs",
        "Assets/*/Hud.cs",
        "**/*.{cs,shader}",
        "{Assets,Packages}/**/*.cs",
        "Assets/Scripts/[CU]*/**",
        "Assets/Scripts/[!C]*/*.cs",
        "Assets/Scripts/[A-D]*/*",
        "**/Dam?ge.cs",
        "**/*Damage*",
        "Assets/**/Combat/*.cs",
        "./Assets/**",
        "**",
        "**/.hidden/**",
        "**/.*",
        "Assets/Scripts/Combat/Damage.cs",
        "**/combat/**",
        "ASSETS/**/*.CS",
        "**/ui/*",
        "Assets/{Scripts/UI,Shaders}",
        "**/{a}.cs",
        "#*",
        "!Assets/**",
    ];
    let paths = [
        "Assets/Scripts/Combat/Damage.cs",
        "Assets/Scripts/UI/Hud.cs",
        "Assets/Hud.cs",
        "Assets/UI/Hud.cs",
        "Packages/Core/Runtime/Bus.cs",
        "Assets/Shaders/Toon.shader",
        "Damage.cs",
        "Assets/.hidden/Secret.cs",
        ".github/workflows/ci.yml",
        "Assets/Scripts/Combat/Sub/Deep.cs",
        "Assets/{a}.cs",
        "Assets/.env",
    ];
    let tmp = TempDir::new().unwrap();
    let dir = sb_log::node_fs::canonicalize(tmp.path()).unwrap();
    for path in paths {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "").unwrap();
    }
    let nocase = Platform::current() != Platform::Linux;
    let key = |path: &str| {
        if nocase {
            sb_js::to_lower_case(path)
        } else {
            path.to_owned()
        }
    };
    let mut selected_in_all = 0;
    for pattern in patterns {
        let mut base = pattern.trim_end_matches('/');
        while let Some(shorter) = base.strip_suffix("/**") {
            base = shorter;
        }
        let base = if base.is_empty() { pattern } else { base };
        let under = format!("{base}/**");
        let options = Glob {
            nodir: true,
            ..Glob::new(&dir)
        };
        let oracle: std::collections::HashSet<String> = glob(&[base, &under], &options)
            .unwrap()
            .iter()
            .map(|path| key(&path.replace(std::path::MAIN_SEPARATOR, "/")))
            .collect();
        selected_in_all += oracle.len();
        let in_scope = filter_in(pattern, dir.to_str().unwrap(), None);
        for path in paths {
            assert_eq!(
                in_scope.matches(dir.join(path).to_str().unwrap()),
                oracle.contains(&key(path)),
                "{pattern} vs {path}"
            );
        }
    }
    assert!(selected_in_all > 50);
}

#[test]
fn takes_an_escaped_wildcard_literally_and_matches_case_as_told() {
    let escaped = filter_in(r"**/a\*b.cs", ROOT, Some(false));
    assert!(escaped.matches(&at("Assets/a*b.cs")));
    assert!(!escaped.matches(&at("Assets/axb.cs")));

    assert!(!filter_in("**/combat/**", ROOT, Some(false)).matches(&at("Assets/Combat/D.cs")));
    assert!(filter_in("**/combat/**", ROOT, Some(true)).matches(&at("Assets/Combat/D.cs")));
    assert!(filter_in("Assets/[A-C]*/*", ROOT, Some(true)).matches(&at("Assets/combat/D.cs")));
}

fn follows_the_case_rule(insensitive: bool) {
    pretend_case_insensitive_platform(Some(insensitive));
    let in_scope = filter("**/combat/**");
    pretend_case_insensitive_platform(None);
    assert_eq!(
        in_scope.matches(&at("Assets/Scripts/Combat/Damage.cs")),
        insensitive
    );
    assert!(in_scope.matches(&at("Assets/Scripts/combat/Damage.cs")));
}

#[test]
fn darwin() {
    follows_the_case_rule(true);
}

#[test]
fn win32() {
    follows_the_case_rule(true);
}

#[test]
fn linux() {
    follows_the_case_rule(false);
}

fn glob_problem(pattern: &str) -> Option<String> {
    glob_pattern_problem(&units(pattern), None).unwrap()
}

fn assert_glob_refuses(pattern: &str, start: &str) {
    let found = glob_problem(pattern).unwrap_or_else(|| panic!("{pattern} was taken"));
    assert!(found.starts_with(start), "{pattern}: {found}");
}

#[test]
fn counts_the_star_runs_of_each_path_segment_of_each_a_b_alternative() {
    assert_eq!(glob_problem("**/*Damage*System*.cs"), None);
    assert_eq!(glob_problem("*a*/*b*/*c*"), None);
    assert!(
        glob_problem("**/*a*b*c*d")
            .unwrap()
            .contains("segment '*a*b*c*d' holds 4 '*' wildcards")
    );
    assert_eq!(glob_problem(r"**/*\*\*a**b[*]*.cs"), None);
    assert_eq!(glob_problem("**/*{a,b}*"), None);
    assert!(
        glob_problem("**/*{a,b}*c*")
            .unwrap()
            .contains("too many path segments")
    );
    let nine: Vec<String> = (0..9).map(|i| format!("*{i}*")).collect();
    assert!(
        glob_problem(&format!("**/{{{}}}", nine.join(",")))
            .unwrap()
            .contains("too many path segments")
    );
}

#[test]
fn counts_the_alternatives_glob_s_own_brace_expansion_makes() {
    let has = |pattern: &str, part: &str| {
        let found = glob_problem(pattern).unwrap_or_else(|| panic!("{pattern} was taken"));
        assert!(found.contains(part), "{pattern}: {found}");
    };
    has("**/*?*?*?#{a},b}", "too many path segments");
    has(
        &format!("**/*?*?*?#{}", "{a},b}".repeat(10)),
        "expands to more than 64",
    );
    has("**/*{1..99999}.cs", "expands to more than 64");
    has("**/*{a..i}*.cs", "too many path segments");
    assert_eq!(glob_problem("**/*{a..c}*.cs"), None);
}

#[test]
fn reads_a_pattern_without_braces_the_way_glob_does() {
    assert!(
        glob_problem(r"**/\\*?\\*?\\*?\\*?#")
            .unwrap()
            .contains("holds 4 '*' wildcards")
    );
}

const EXTGLOB: &str = "file_pattern uses extglob syntax";

macro_rules! refuses_extglob {
    ($($name:ident => $pattern:expr),+ $(,)?) => {$(
        #[test]
        fn $name() {
            assert_glob_refuses($pattern, EXTGLOB);
        }
    )+};
}

// `refuses %j, an extglob once braces are expanded`, a row each.
refuses_extglob! {
    refuses_extglob_plus_at_three_marks => "**/{+,@}(?|??|???)#",
    refuses_extglob_plus_star => "**/{+,*}(?|??)#",
    refuses_extglob_plus_at_two_marks => "**/{+,@}(?|??)#",
    refuses_extglob_plus_before_an_empty_brace => "**/+{,}(?|??|???)#",
    refuses_extglob_star_before_an_empty_brace => "**/*{,}(?|??)#",
    refuses_extglob_bang_x => "**/{!,x}(?|??)#",
    refuses_extglob_under_assets => "Assets/**/{@,+}(*|?)*.cs",
    refuses_extglob_unescaped_by_the_expansion => r"**/\\\+(?|??)#{a,b}",
    refuses_extglob_split_over_a_brace => "**/{@},+}(?|??|???)#",
}

const OUTSIDE: &str = "file_pattern must not contain '..' or absolute paths";

macro_rules! refuses_outside {
    ($($name:ident => $pattern:expr),+ $(,)?) => {$(
        #[test]
        fn $name() {
            assert_glob_refuses(&$pattern, OUTSIDE);
        }
    )+};
}

// `refuses %j, which reaches '..' or an absolute path as glob compiles it`, a row each.
refuses_outside! {
    refuses_outside_twelve_escaped_dot_pairs => format!("{}*.{{cs,x}}", r"**/.\./a/b/".repeat(12)),
    refuses_outside_dot_brace_at_the_start => ".{.,x}/Assets/*.cs",
    refuses_outside_dot_brace_after_a_name => "**/Player{.,}.cs",
    refuses_outside_slash_tmp => "{/tmp,Assets}/*.cs",
    refuses_outside_drive_in_a_brace => "{C:/Temp,Assets}/*.cs",
    refuses_outside_escaped_dot => r"Assets/Scripts/.\./Shaders/*.shader",
    refuses_outside_class_dot_then_dot => "Assets/Scripts/[.]./Shaders/*.shader",
    refuses_outside_class_escaped_dot_then_dot => r"Assets/Scripts/[\.]./Shaders/*.shader",
    refuses_outside_dot_then_class_escaped_dot => r"Assets/Scripts/.[\.]/Shaders/*.shader",
    refuses_outside_class_escaped_dot_then_escaped_dot => r"Assets/Scripts/[\.]\./Shaders/*.shader",
    refuses_outside_escaped_dot_then_class_escaped_dot => r"Assets/Scripts/\.[\.]/Shaders/*.shader",
    refuses_outside_two_classes => "Assets/Scripts/[.][.]/Shaders/*.shader",
    refuses_outside_range_then_dot => "Assets/Scripts/[.-.]./Shaders/*.shader",
    refuses_outside_dot_then_range => "Assets/Scripts/.[.-.]/Shaders/*.shader",
    refuses_outside_after_an_empty_brace => r"Assets/x{,}/[\\\.]./Shaders/*.shader",
    refuses_outside_drive_in_a_class => r"[\C]:/Temp/*.cs",
}

#[test]
fn still_takes_dots_escapes_and_sequences_that_stay_inside_the_project() {
    for pattern in [
        r"**/*\.cs",
        "**/.{config,hidden}/*.json",
        "Assets/{Scripts,Shaders}/**/*.{cs,shader}",
        "**/Wave{1..3}.cs",
        "**/[.]config/*",
        r"Assets/[\.]hidden/*.cs",
    ] {
        assert_eq!(glob_problem(pattern), None, "{pattern}");
    }
}

#[test]
fn bounds_the_length_of_the_alternatives_glob_compiles_not_file_pattern_s() {
    let pattern = format!("**/{}{}", "x".repeat(200), "{a},b}".repeat(6));
    assert_glob_refuses(
        &pattern,
        "file_pattern's {a,b} alternatives expand past 1024 characters",
    );
}

#[test]
fn keeps_file_pattern_problem_s_limits_and_names_the_argument_it_was_given() {
    let named = |pattern: &str| {
        glob_pattern_problem(&units(pattern), Some("pattern"))
            .unwrap()
            .unwrap()
    };
    assert!(named("**/+(?|??)#").starts_with("pattern uses extglob syntax"));
    assert!(named(&"{a,b}".repeat(12)).starts_with("pattern expands to more than 64"));
    assert_glob_refuses(
        &format!("**/{}", "a".repeat(MAX_FILE_PATTERN_LENGTH)),
        "file_pattern is too long",
    );
    assert_eq!(
        glob_problem("**/*.{cs,shader,compute,hlsl,cginc,json,xml,yaml}"),
        None
    );
}
