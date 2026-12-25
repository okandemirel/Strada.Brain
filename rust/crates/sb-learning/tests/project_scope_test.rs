//! `src/learning/project-scope.test.ts`.
//!
//! The run's fingerprints (`buildProjectWorldMemorySection`, a later unit) are given as what
//! the original made for the same paths.

#![allow(clippy::unwrap_used)]

use sb_js::JsString;
use sb_learning::learning::project_scope::{
    create_project_scope_fingerprint, project_scope_matches,
};

fn matches(a: Option<&str>, b: Option<&str>) -> bool {
    let (a, b) = (a.map(JsString::from), b.map(JsString::from));
    project_scope_matches(a.as_ref(), b.as_ref())
}

fn fingerprint(path: &str) -> String {
    create_project_scope_fingerprint(Some(path))
        .unwrap()
        .to_string_lossy()
}

const P: &str = "root=/home/user/project";

#[test]
fn returns_true_when_both_fingerprints_are_identical() {
    assert!(matches(Some(P), Some(P)));
}

#[test]
fn returns_true_when_artifact_fingerprint_starts_with_runtime_fingerprint_child_scope() {
    assert!(matches(Some("root=/home/user/project/sub"), Some(P)));
}

#[test]
fn returns_true_when_runtime_fingerprint_starts_with_artifact_fingerprint_parent_scope() {
    assert!(matches(Some(P), Some("root=/home/user/project/sub")));
}

#[test]
fn returns_false_when_fingerprints_are_completely_different() {
    assert!(!matches(
        Some("root=/home/user/alpha"),
        Some("root=/home/user/beta")
    ));
}

#[test]
fn returns_false_when_artifact_fingerprint_is_null() {
    assert!(!matches(None, Some(P)));
}

#[test]
fn returns_false_when_runtime_fingerprint_is_null() {
    assert!(!matches(Some(P), None));
}

// `undefined` and `null` are one `None` here.
#[test]
fn returns_false_when_artifact_fingerprint_is_undefined() {
    assert!(!matches(None, Some(P)));
}

#[test]
fn returns_false_when_runtime_fingerprint_is_undefined() {
    assert!(!matches(Some(P), None));
}

#[test]
fn returns_false_when_both_are_null() {
    assert!(!matches(None, None));
}

#[test]
fn returns_false_when_both_are_undefined() {
    assert!(!matches(None, None));
}

#[test]
fn returns_false_when_artifact_fingerprint_is_an_empty_string() {
    assert!(!matches(Some(""), Some(P)));
}

#[test]
fn returns_false_when_runtime_fingerprint_is_an_empty_string() {
    assert!(!matches(Some(P), Some("")));
}

#[test]
fn returns_false_when_artifact_fingerprint_is_whitespace_only() {
    assert!(!matches(Some("   "), Some(P)));
}

#[test]
fn trims_whitespace_before_comparing() {
    assert!(matches(Some("  root=/home/user/project  "), Some(P)));
}

#[test]
fn a_sibling_project_whose_name_extends_this_ones_is_not_the_same_scope() {
    assert!(!matches(
        Some("root=/a/Tower"),
        Some("root=/a/TowerDefense")
    ));
    assert!(!matches(
        Some("root=/a/TowerDefense"),
        Some("root=/a/Tower")
    ));
    assert!(!matches(Some("root=/a/my"), Some("root=/a/my_game")));
}

#[test]
fn normalized_fingerprints_keep_their_parent_child_and_exact_matches() {
    let tower = fingerprint("/work/Tower");
    let defense = fingerprint("/work/TowerDefense");
    let run = |f: &str| format!("{f} analysis unavailable");
    assert!(!matches(Some(&tower), Some(&run(&defense))));
    assert!(matches(Some(&tower), Some(&run(&tower))));
    assert!(matches(Some(&tower), Some(&tower)));
    assert!(matches(Some("root=/a/"), Some("root=/a/b")));
}

#[test]
fn guidance_learned_in_one_project_does_not_reach_a_sibling_that_only_extends_its_name() {
    let learned = fingerprint("/work/Tower");
    for (sibling, run) in [
        (
            "/work/Tower-Defense",
            "root work tower_defense analysis unavailable",
        ),
        ("/work/Tower_v2", "root work tower_v2 analysis unavailable"),
        (
            "/work/Tower.old",
            "root work tower_old analysis unavailable",
        ),
        (
            "/work/Tower Copy",
            "root work tower_copy analysis unavailable",
        ),
    ] {
        assert!(!matches(Some(&learned), Some(run)), "run in {sibling}");
        assert!(
            !matches(Some(&learned), Some(&fingerprint(sibling))),
            "list in {sibling}"
        );
    }
}

#[test]
fn the_same_project_and_a_folder_inside_it_still_match() {
    let learned = fingerprint("/work/Tower-Defense");
    for run in [
        "root work tower_defense analysis unavailable",
        "root work tower_defense client analysis unavailable",
    ] {
        assert!(matches(Some(&learned), Some(run)));
    }
    // The run's fingerprint of the path with a trailing slash is the first one above.
    assert!(matches(
        Some(&learned),
        Some(&fingerprint("/work/Tower-Defense"))
    ));
    assert!(!matches(
        Some(&learned),
        Some("root work tower analysis unavailable")
    ));
}

#[test]
fn holds_for_windows_paths_and_non_ascii_folder_names() {
    let learned = fingerprint("C:\\Oyunlar\\Kule");
    assert!(matches(
        Some(&learned),
        Some("root c_ oyunlar kule analysis unavailable")
    ));
    assert!(!matches(
        Some(&learned),
        Some("root c_ oyunlar kule_savunma analysis unavailable")
    ));
    assert!(!matches(
        Some(&fingerprint("/oyun/Kule")),
        Some("root oyun kuleçi analysis unavailable")
    ));
}
