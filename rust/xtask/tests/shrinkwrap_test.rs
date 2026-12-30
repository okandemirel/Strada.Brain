//! Port of src/tests/unit/verify-installed-shrinkwrap.test.ts.

#![allow(clippy::unwrap_used)]

use sb_js::json;
use xtask::shrinkwrap::{Comparison, compare_install_to_shrinkwrap};

const SHRINKWRAP: &str = r#"{"packages":{
  "":{"version":"1.2.3"},
  "node_modules/uuid":{"version":"11.1.1"},
  "node_modules/botbuilder":{"version":"4.23.3"},
  "node_modules/vitest":{"version":"3.0.0","dev":true},
  "node_modules/@esbuild/darwin-arm64":{"version":"0.28.1","optional":true},
  "node_modules/fsevents":{"version":"2.3.3","devOptional":true}}}"#;

fn compare(installed: &[(&str, &str)]) -> Comparison {
    compare_install_to_shrinkwrap(&json::parse(SHRINKWRAP).unwrap(), |location| {
        installed
            .iter()
            .find(|(l, _)| *l == location)
            .map(|(_, v)| (*v).to_owned())
    })
    .unwrap()
}

const UUID: (&str, &str) = ("node_modules/uuid", "11.1.1");
const BOTBUILDER: (&str, &str) = ("node_modules/botbuilder", "4.23.3");

#[test]
fn passes_a_tree_that_matches_every_pinned_runtime_package() {
    let got = compare(&[UUID, BOTBUILDER]);
    assert_eq!((got.checked, got.problems.len()), (2, 0));
}

#[test]
fn names_a_package_the_install_resolved_past_the_shrinkwrap_the_dropped_override_case() {
    let got = compare(&[("node_modules/uuid", "10.0.0"), BOTBUILDER]);
    assert_eq!(
        got.problems,
        ["node_modules/uuid: installed 10.0.0, the shrinkwrap pins 11.1.1"]
    );
}

#[test]
fn names_a_pinned_runtime_package_that_is_missing() {
    assert_eq!(
        compare(&[UUID]).problems,
        ["node_modules/botbuilder: missing (the shrinkwrap pins 4.23.3)"]
    );
}

#[test]
fn skips_dev_entries_and_tolerates_absent_optional_ones_but_checks_an_optional_one_that_is_present()
{
    assert!(compare(&[UUID, BOTBUILDER]).problems.is_empty());
    let got = compare(&[
        UUID,
        BOTBUILDER,
        ("node_modules/@esbuild/darwin-arm64", "0.27.0"),
    ]);
    assert_eq!(
        got.problems,
        ["node_modules/@esbuild/darwin-arm64: installed 0.27.0, the shrinkwrap pins 0.28.1"]
    );
}
