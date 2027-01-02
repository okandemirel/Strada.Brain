//! Port of src/tests/fix-guarded.test.ts: real git and a real child vitest over a fixture
//! repository. The three cases that run the printed rewrites are in fix_guarded_rewrite_test.rs.

#![allow(clippy::unwrap_used)]
#![cfg(unix)]

mod common;
mod fix_world;

use std::ffi::OsString;

use fix_world::{Fixture, fixture, judge, run_gate};
use xtask::fix_guarded::{
    Change, Plan, child_env, classify_path, emitted_code, is_fix_subject, plan_fix_commit,
};
use xtask::test_integrity::{governed_changes, trailer_block};

#[test]
fn reads_every_conventional_spelling_of_a_fix_subject_and_nothing_else() {
    for subject in [
        "fix: a",
        "fix(scope): a",
        "fix(a, b): a",
        "fix!: a",
        "fix(x)!: a",
        "Fix(x): a",
        "FIX: a",
        "fix (x): a",
        "fix(x) : a",
        " fix: a",
    ] {
        assert!(is_fix_subject(subject), "{subject}");
    }
    for subject in [
        "fixup! fix(x): a",
        "Fix the setup wizard",
        "feat(fix): a",
        "fix(x) a",
        "Revert \"fix(x): a\"",
        "fixes: a",
        "hotfix: a",
        "chore: bump version",
    ] {
        assert!(!is_fix_subject(subject), "{subject}");
    }
}

#[test]
fn sorts_paths_into_tests_source_docs_and_config_and_leaves_the_web_portal_to_its_own_runner() {
    for (path, kind) in [
        ("src/a.test.ts", "test"),
        ("web-portal/src/a.test.tsx", "test"),
        ("src/a.ts", "source"),
        ("scripts/ci/gates.mjs", "source"),
        ("scripts/backup.sh", "source"),
        ("docs/a.md", "doc"),
        ("README.md", "doc"),
        ("package.json", "config"),
        ("docs/architecture/repo_map.yaml", "doc"),
        ("vitest.config.ts", "config"),
        (".gitignore", "config"),
        (".github/workflows/ci.yml", "config"),
        ("web-portal/src/App.tsx", "other"),
        ("assets/logo.png", "other"),
    ] {
        assert_eq!(classify_path(path).name(), kind, "{path}");
    }
}

fn change(status: &str, path: &str, old_path: &str) -> Change {
    Change {
        status: status.to_owned(),
        path: path.to_owned(),
        old_path: old_path.to_owned(),
        code_changed: None,
        inline_tests: false,
    }
}

fn modified(path: &str) -> Change {
    change("M", path, path)
}

fn plan(changes: &[Change]) -> Plan {
    plan_fix_commit("fix: a", "fix: a\n", changes)
}

#[test]
fn asks_a_fix_whose_only_test_is_the_web_portals_for_a_test_vitest_runs_and_counts_a_deleted_test_as_no_test()
 {
    let finding = |changes: &[Change]| match plan(changes) {
        Plan::Finding(f) => f,
        other => panic!("{other:?}"),
    };
    let src = modified("src/a.ts");
    assert!(
        finding(&[src.clone(), modified("web-portal/src/a.test.tsx")])
            .contains("touches no test file vitest runs")
    );
    assert!(
        finding(&[src.clone(), change("D", "src/a.test.ts", "src/a.test.ts")])
            .contains("touches no test file")
    );
    let renamed = change("R090", "src/b.test.ts", "src/a.test.ts");
    assert!(matches!(plan(&[src, renamed]), Plan::Run { tests, .. } if tests == ["src/b.test.ts"]));
}

#[test]
fn does_not_revert_a_deleted_source_file_whose_return_alone_restores_a_module_nothing_imports() {
    let test = modified("src/a.test.ts");
    let gone = change("D", "src/old-helper.ts", "src/old-helper.ts");
    let Plan::Run {
        sources, skipped, ..
    } = plan(&[test, gone.clone(), modified("src/a.ts")])
    else {
        panic!("not judged");
    };
    let paths: Vec<&str> = sources.iter().map(|s| s.path.as_str()).collect();
    assert_eq!(paths, ["src/a.ts"]);
    assert_eq!(skipped, [("src/old-helper.ts".to_owned(), "deleted")]);
    assert!(
        matches!(plan(&[gone]), Plan::NotJudged { why } if why.starts_with(
            "exempt: no source file changes its code (source; src/old-helper.ts deleted)"
        ))
    );
}

#[test]
fn sees_through_types_and_comments_the_same_emitted_code_is_no_change_a_test_could_see() {
    let (root, env) = (common::repository(), std::env::vars_os().collect());
    let emit = |text: Option<&str>, file: &str| emitted_code(&root, &env, text, file).unwrap();
    let a = emit(
        Some("import type { T } from './t.js';\nexport const f = (x: number): number => x + 1;\n"),
        "a.ts",
    );
    let b = emit(
        Some("// why\nexport interface I { y: string }\nexport const f = (x: number) => x + 1;\n"),
        "a.ts",
    );
    let c = emit(Some("export const f = (x: number) => x + 2;\n"), "a.ts");
    assert_eq!(a, b);
    assert_ne!(a, c);
    assert_eq!(
        emit(Some("export type Only = string;\n"), "t.ts"),
        emit(None, "t.ts")
    );
}

#[test]
fn hands_the_child_vitest_the_cpu_budget_and_no_git_or_parent_vitest_variables() {
    let env = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect()
    };
    assert_eq!(
        child_env(&env(&[
            ("VITEST_MAX_WORKERS", "2"),
            ("VITEST_WORKER_ID", "3"),
            ("VITEST", "true"),
            ("GIT_DIR", "/x/.git"),
            ("PATH", "/bin"),
        ])),
        env(&[("VITEST_MAX_WORKERS", "2"), ("PATH", "/bin")])
    );
}

fn findings(f: &Fixture, sha: &str) -> Vec<String> {
    judge(f, sha).findings
}

#[test]
fn passes_a_fix_whose_test_turns_red_when_the_fix_is_put_back() {
    let f = fixture();
    let verdict = judge(&f, &f.guarded);
    assert!(verdict.judged);
    assert_eq!(verdict.findings, [] as [String; 0]);
}

#[test]
fn names_the_file_when_the_commits_test_stays_green_with_the_fix_undone_38() {
    let f = fixture();
    let verdict = judge(&f, &f.test_not_on_fix);
    assert!(verdict.judged);
    assert_eq!(verdict.findings.len(), 1);
    assert!(
        verdict.findings[0]
            .starts_with("src/shout.ts: reverting it leaves src/shout.test.ts green")
    );
}

#[test]
fn reverts_file_by_file_of_two_fixed_files_names_only_the_one_no_test_depends_on_56() {
    let f = fixture();
    let found = findings(&f, &f.one_of_two);
    assert_eq!(found.len(), 1);
    assert!(found[0].starts_with("src/right.ts: reverting it leaves src/left.test.ts green"));
}

#[test]
fn names_a_fix_that_touches_no_test_file() {
    let f = fixture();
    assert_eq!(
        findings(&f, &f.no_test),
        ["changes src/add.ts and touches no test file vitest runs (src/ or tests/)"]
    );
}

#[test]
fn names_a_fix_whose_own_test_fails_with_the_fix_in_place_since_no_revert_can_then_be_judged() {
    let f = fixture();
    let found = findings(&f, &f.red_with_fix);
    assert_eq!(found.len(), 1);
    assert!(found[0].starts_with("its tests (src/broken.test.ts) fail with the fix in place"));
}

#[test]
fn exempts_by_rule_a_fix_that_changes_no_source_code_types_or_comments_only_docs_only_config_only_tests_only()
 {
    let f = fixture();
    for sha in [&f.type_only, &f.docs_only, &f.config_only, &f.test_only] {
        let verdict = judge(&f, sha);
        assert!(!verdict.judged, "{sha}");
        assert!(verdict.findings.is_empty());
        assert!(
            verdict
                .why
                .unwrap()
                .starts_with("exempt: no source file changes its code")
        );
    }
}

#[test]
fn exempts_a_fix_that_says_why_in_a_fix_unguarded_sentence_and_not_one_that_says_a_word() {
    let f = fixture();
    let verdict = judge(&f, &f.said_why);
    assert!(!verdict.judged);
    assert!(
        verdict
            .why
            .unwrap()
            .starts_with("exempt: Fix-Unguarded: the test machine")
    );
    let found = findings(&f, &f.said_a_word);
    assert_eq!(found.len(), 1);
    assert!(found[0].contains("touches no test file"));
}

#[test]
fn reads_fix_unguarded_only_as_a_trailer_of_the_messages_last_paragraph_never_from_a_line_of_the_body()
 {
    let f = fixture();
    let found = findings(&f, &f.wrapped_word);
    assert_eq!(found.len(), 1);
    assert!(found[0].contains("touches no test file"));
    let why =
        "Fix-Unguarded: the test machine runs one locale, where both spellings give the same text.";
    let exempt = |message: String| {
        matches!(
            plan_fix_commit("fix: a", &message, &[modified("src/a.ts")]),
            Plan::NotJudged { .. }
        )
    };
    let by = "Co-Authored-By: x <x@example.invalid>";
    assert!(exempt(format!("fix: a\n\nBody.\n\n{why}\n{by}\n")));
    assert!(exempt(format!(
        "fix: a\r\n\r\nBody.\r\n\r\n{by}\r\n{why}\r\n\r\n"
    )));
    assert!(exempt(format!(
        "fix: a\n\n{why}\n  and it wraps onto an indented line\n"
    )));
    // Not the last paragraph, or a last paragraph that is prose: no trailer.
    assert!(!exempt(format!("fix: a\n\n{why}\n\n{by}\n")));
    assert!(!exempt(format!(
        "fix: a\n\nThe gate prints how to put the\n{why}\n"
    )));
    assert!(!exempt(format!("{why}\n")));
    assert_eq!(
        trailer_block("fix: a\n\nBody.\n\nA-B: c\nD: e\n\n"),
        "A-B: c\nD: e"
    );
}

#[test]
fn does_not_judge_a_commit_that_is_not_a_fix() {
    let f = fixture();
    let verdict = judge(&f, &f.not_fix);
    assert!(!verdict.judged);
    assert_eq!(verdict.why.as_deref(), Some("not a fix commit"));
}

#[test]
fn fails_the_command_over_a_range_with_an_unguarded_fix_naming_it_and_passes_a_range_with_none() {
    let f = fixture();
    let red = run_gate(&f, &format!("{}~1", f.no_test), &f.no_test);
    assert_eq!(red.status, 1);
    assert!(
        red.stderr
            .contains("changes src/add.ts and touches no test file")
    );
    assert!(
        red.stderr
            .contains("docs/contracts/fix-needs-a-red-test.md")
    );
    let green = run_gate(&f, &format!("{}~1", f.type_only), &f.said_why);
    assert_eq!(green.status, 0, "{}{}", green.stdout, green.stderr);
    assert!(green.stdout.contains("5 fix commit(s), 0 unguarded"));
}

#[test]
fn gates_mjs_runs_this_script_over_the_branch_and_a_change_to_the_script_is_governed() {
    let list = xtask::gates::gates(
        "base",
        &[],
        xtask::dist_build::Gate::Skip(String::new()),
        "xtask",
    );
    let gate = list.iter().find(|g| g.name == "fix guarded").unwrap();
    assert!(matches!(&gate.action, xtask::gates::Action::Command(words)
        if words[..4] == ["xtask", "fix-guarded", "--base", "base"]));
    assert_eq!(
        governed_changes(&["scripts/ci/check-fix-guarded.mjs".to_owned()]),
        ["scripts/ci/check-fix-guarded.mjs"]
    );
}
