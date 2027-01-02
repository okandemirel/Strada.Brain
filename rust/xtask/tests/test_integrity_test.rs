//! Port of src/test-integrity.test.ts: the commit layer over fixtures, and the tree itself.
//! Contract: docs/contracts/test-integrity.md, rule no-test-bent-to-green.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};

use xtask::test_integrity::{
    CommitInput, Counts, FileChange, PINS, Pin, PinValue, Shape, find_weakening, is_test_path,
    judge_commit, measure_test_text, pin_loosening, read_pin, removed_assertion_lines,
};

const OLD: &str = r##"describe("parser", () => {
  it("reads a header", () => {
    expect(parse("# A")).toEqual({ title: "A" });
    expect(parse("#")).toBeNull();
  });
  it("reads a body", () => {
    expect(parse("x").body).toBe("x");
  });
});
"##;

fn change(after: Option<&str>, removed_assertions: usize) -> FileChange {
    FileChange {
        path: "src/parser.test.ts".to_owned(),
        before: Some(OLD.to_owned()),
        after: after.map(str::to_owned),
        removed_assertions,
    }
}

fn weakening(change: FileChange, source_changed: bool) -> Vec<String> {
    find_weakening(&[change], source_changed)
}

#[test]
fn reads_the_shapes_it_counts_and_not_prose_that_merely_mentions_them() {
    let counts = |cases, assertions, skips, commented| Counts {
        cases,
        assertions,
        skips,
        commented,
    };
    assert_eq!(measure_test_text(OLD), counts(2, 3, 0, 0));
    let skipped = "it.skip(\"a\", f);\ntest.todo(\"b\");\ndescribe.skipIf(win)(\"c\", f);\nit.only(\"d\", f);\nxit(\"e\", f);";
    assert_eq!(measure_test_text(skipped).skips, 5);
    assert_eq!(
        measure_test_text("// it(\"was here\", () => {\n  // expect(x).toBe(1);").commented,
        2
    );
    assert_eq!(
        measure_test_text("// it (Codex, round 7) became a bundle\n// test the parser").commented,
        0
    );
    assert_eq!(measure_test_text("const ok = /x/.test(s);").cases, 0);
}

#[test]
fn names_a_removed_case_and_a_removed_assertion() {
    let fewer = "describe(\"parser\", () => {\n  it(\"reads a header\", () => {\n    expect(parse(\"# A\")).toEqual({ title: \"A\" });\n  });\n});\n";
    assert_eq!(
        weakening(change(Some(fewer), 0), true),
        [
            "src/parser.test.ts: 1 test case(s) removed",
            "src/parser.test.ts: 2 assertion(s) removed",
        ]
    );
}

#[test]
fn names_an_added_skip_and_a_commented_out_case_even_when_the_case_count_holds() {
    let skipped = OLD.replacen("it(\"reads a body\"", "it.skip(\"reads a body\"", 1);
    assert_eq!(
        weakening(change(Some(&skipped), 0), true),
        ["src/parser.test.ts: 1 skip/only/todo marker(s) added"]
    );
    let commented = OLD.replacen(
        "  it(\"reads a body\", () => {",
        "  // it(\"reads a body\", () => {\n  it(\"reads a body later\", () => {",
        1,
    );
    assert_eq!(
        weakening(change(Some(&commented), 0), true),
        ["src/parser.test.ts: 1 commented-out test or assertion line(s) added"]
    );
}

#[test]
fn names_a_deleted_test_file_and_a_new_one_that_ships_skipped() {
    assert_eq!(
        weakening(change(None, 0), true),
        ["src/parser.test.ts: test file deleted (2 cases, 3 assertions)"]
    );
    let born = FileChange {
        path: "src/new.test.ts".to_owned(),
        before: None,
        after: Some("it.todo(\"later\");".to_owned()),
        removed_assertions: 0,
    };
    assert_eq!(
        weakening(born, true),
        ["src/new.test.ts: 1 skip/only/todo marker(s) added"]
    );
}

#[test]
fn names_an_assertion_rewritten_by_a_commit_that_changes_no_source_and_not_one_that_follows_a_source_change()
 {
    // The 375b55d0 shape: same number of assertions, a looser one, and no code changed.
    let looser = OLD.replacen("toBe(\"x\")", "toBeTruthy()", 1);
    assert_eq!(
        weakening(change(Some(&looser), 1), false),
        [
            "src/parser.test.ts: 1 existing assertion line(s) rewritten in a commit that changes no source"
        ]
    );
    assert!(weakening(change(Some(&looser), 1), true).is_empty());
    let diff = "--- a/x.test.ts\n+++ b/x.test.ts\n-    expect(a).toBe(\"x\");\n+    expect(a).toBeTruthy();\n-  // expect(b);";
    assert_eq!(removed_assertion_lines(diff), 1);
}

#[test]
fn passes_a_commit_that_only_adds_tests() {
    let more = format!(
        "{}  it(\"reads a footer\", () => {{\n    expect(1).toBe(1);\n  }});\n}});\n",
        OLD.strip_suffix("});\n").unwrap()
    );
    assert!(weakening(change(Some(&more), 0), false).is_empty());
}

fn justification(message: &str) -> Option<String> {
    judge_commit(&CommitInput {
        message: message.to_owned(),
        files: vec![change(None, 0)],
        source_changed: true,
        pins: Vec::new(),
        changed_paths: Vec::new(),
    })
    .justification
}

#[test]
fn accepts_a_weakening_only_with_its_own_test_weakened_sentence() {
    let said = "fix: drop the v1 parser\n\nTest-Weakened: the v1 parser and its tests are gone; v2 is covered in parser-v2.test.ts.\n";
    assert!(
        justification(said)
            .unwrap()
            .starts_with("Test-Weakened: the v1 parser")
    );
    assert_eq!(justification("fix: x\n\nTest-Weakened: ok\n"), None);
    assert_eq!(justification("fix: x\n\nthe test was wrong\n"), None);
}

#[test]
fn reads_test_weakened_only_in_the_trailer_block_not_on_a_body_line() {
    let wrapped = "fix: drop the v1 parser\n\nThe old parser was dropped and the text wrapped so that\nTest-Weakened: the v1 parser and its tests are gone.\nAnd the body goes on.\n\nRefs: #1\n";
    assert_eq!(justification(wrapped), None);
    let trailer = "fix: drop the v1 parser\n\nBody.\n\nRefs: #1\nTest-Weakened: the v1 parser and its tests are gone.\n";
    assert!(
        justification(trailer)
            .unwrap()
            .starts_with("Test-Weakened: the v1 parser")
    );
}

fn record(entries: &[(&str, f64)]) -> PinValue {
    PinValue::Record(entries.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect())
}

fn loosening(pin: &Pin, before: Option<PinValue>, after: Option<PinValue>) -> Vec<String> {
    pin_loosening(pin, before.as_ref(), after.as_ref())
}

#[test]
fn names_every_loosened_pin_and_no_tightened_one() {
    let [baseline, skips, none, counts, ..] = &PINS;
    assert_eq!(
        loosening(
            baseline,
            Some(record(&[("a.ts", 1.0)])),
            Some(record(&[("a.ts", 2.0), ("b.ts", 1.0)]))
        ),
        [
            "src/path-containment-ratchet.test.ts BASELINE a.ts 1 -> 2",
            "src/path-containment-ratchet.test.ts BASELINE gained b.ts (1)",
        ]
    );
    assert!(
        loosening(
            skips,
            Some(record(&[("a.ts", 2.0)])),
            Some(record(&[("a.ts", 1.0)]))
        )
        .is_empty()
    );
    let number = |n| Some(PinValue::Number(n));
    assert_eq!(
        loosening(none, number(2.0), number(3.0)),
        ["src/goals/gate-askers.test.ts PINNED_NONE 2 -> 3"]
    );
    assert!(loosening(none, number(3.0), number(2.0)).is_empty());
    assert_eq!(
        loosening(
            counts,
            Some(record(&[("rules", 3.0), ("errorRules", 3.0)])),
            Some(record(&[("rules", 2.0)]))
        ),
        [
            "src/contracts.test.ts PINNED rules 3 -> 2",
            "src/contracts.test.ts PINNED errorRules 3 -> gone",
        ]
    );
    assert!(
        loosening(
            counts,
            Some(record(&[("rules", 3.0)])),
            Some(record(&[("rules", 4.0)]))
        )
        .is_empty()
    );
    assert_eq!(
        loosening(none, number(2.0), None),
        ["src/goals/gate-askers.test.ts PINNED_NONE removed"]
    );
    assert!(loosening(none, None, number(5.0)).is_empty());
}

#[test]
fn treats_a_new_or_raised_wall_clock_frozen_mark_like_a_raised_wall_clock_baseline_line() {
    let marks = PINS
        .iter()
        .find(|p| p.name == "WALL_CLOCK_FROZEN_MARKS")
        .unwrap();
    assert_eq!(marks.file, "src/tests/wall-clock-assertions.test.ts");
    assert_eq!(marks.shape, Shape::Record);
    assert_eq!(marks.direction, xtask::test_integrity::Direction::Up);
    let one = |n| Some(record(&[("src/a.test.ts", n)]));
    assert_eq!(
        loosening(marks, Some(record(&[])), one(1.0)),
        [
            "src/tests/wall-clock-assertions.test.ts WALL_CLOCK_FROZEN_MARKS gained src/a.test.ts (1)"
        ]
    );
    assert_eq!(
        loosening(marks, one(1.0), one(2.0)),
        ["src/tests/wall-clock-assertions.test.ts WALL_CLOCK_FROZEN_MARKS src/a.test.ts 1 -> 2"]
    );
    assert!(loosening(marks, one(2.0), one(1.0)).is_empty());
    assert!(loosening(marks, one(1.0), Some(record(&[]))).is_empty());
    let text = "const WALL_CLOCK_FROZEN_MARKS: Readonly<Record<string, number>> = {\n  \"src/a.test.ts\": 1,\n};\n";
    assert_eq!(read_pin(Some(text), marks), one(1.0));
    let empty = "const WALL_CLOCK_FROZEN_MARKS: Readonly<Record<string, number>> = {};\n";
    assert_eq!(read_pin(Some(empty), marks), Some(record(&[])));
}

fn tree_file(file: &str) -> String {
    std::fs::read_to_string(common::repository().join(file)).unwrap()
}

#[test]
fn can_read_every_pin_it_guards_from_the_tree_as_it_is() {
    // A renamed constant would make a pin invisible to the parent comparison.
    for pin in &PINS {
        let text = tree_file(pin.file);
        let value = read_pin(Some(&text), pin);
        let value = value.unwrap_or_else(|| panic!("{} {}", pin.file, pin.name));
        if let PinValue::Record(entries) = value
            && entries.is_empty()
        {
            // An empty record is read only where the source spells the empty literal.
            let mut literal =
                xtask::support::re(&format!(r"const {}\b[^=]*=\s*\{{\s*\}}", pin.name), "");
            assert!(
                xtask::support::matches(&mut literal, &text),
                "{} {}",
                pin.file,
                pin.name
            );
        }
    }
}

/* ---- the tree ------------------------------------------------------------ */

const SELF: &str = "src/test-integrity.test.ts";

fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "node_modules" || name == "static" {
            continue;
        }
        if std::fs::metadata(entry.path()).unwrap().is_dir() {
            walk(&entry.path(), found);
        } else if is_test_path(&name) {
            found.push(entry.path());
        }
    }
}

fn tree_counts() -> Vec<(String, Counts)> {
    let root = common::repository();
    let mut files = Vec::new();
    for top in ["src", "tests", "web-portal/src"] {
        walk(&root.join(top), &mut files);
    }
    files
        .iter()
        .map(|f| {
            f.strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                // The original's `relative(REPO, file).split(sep).join("/")`.
                .replace(std::path::MAIN_SEPARATOR, "/")
        })
        .filter(|f| f != SELF)
        .map(|f| {
            let counts = measure_test_text(&tree_file(&f));
            (f, counts)
        })
        .collect()
}

/// The ratchet's own numbers, read from where they are kept.
fn skip_baseline() -> Vec<(String, f64)> {
    let pin = PINS.iter().find(|p| p.name == "SKIP_BASELINE").unwrap();
    match read_pin(Some(&tree_file(pin.file)), pin) {
        Some(PinValue::Record(entries)) if !entries.is_empty() => entries,
        other => panic!("SKIP_BASELINE cannot be read: {other:?}"),
    }
}

fn allowed(baseline: &[(String, f64)], file: &str) -> f64 {
    baseline
        .iter()
        .find(|(f, _)| f == file)
        .map_or(0.0, |(_, n)| *n)
}

#[test]
fn no_test_file_holds_a_commented_out_case_or_assertion() {
    let commented: Vec<String> = tree_counts()
        .into_iter()
        .filter(|(_, c)| c.commented > 0)
        .map(|(f, c)| format!("{f}: {}", c.commented))
        .collect();
    assert!(
        commented.is_empty(),
        "delete the test, or make it run — a commented-out test is a passing lie: {commented:?}"
    );
}

#[test]
fn no_file_gained_a_skip_marker() {
    let baseline = skip_baseline();
    let grown: Vec<String> = tree_counts()
        .into_iter()
        .filter(|(f, c)| c.skips as f64 > allowed(&baseline, f))
        .map(|(f, c)| format!("{f}: {} -> {}", allowed(&baseline, &f), c.skips))
        .collect();
    assert!(
        grown.is_empty(),
        "make the test run here, or justify the skip with Test-Weakened: in the commit: {grown:?}"
    );
}

#[test]
fn the_skip_baseline_is_lowered_as_soon_as_a_skip_goes_away() {
    let counts = tree_counts();
    let stale: Vec<String> = skip_baseline()
        .into_iter()
        .filter_map(|(f, n)| {
            let now = counts
                .iter()
                .find(|(g, _)| *g == f)
                .map_or(0, |(_, c)| c.skips);
            ((now as f64) < n).then(|| format!("{f}: baseline {n}, now {now}"))
        })
        .collect();
    assert!(
        stale.is_empty(),
        "lower these lines in SKIP_BASELINE (delete at zero) so the ratchet holds: {stale:?}"
    );
}

#[test]
fn ci_and_the_pre_push_hook_both_run_the_commit_layer() {
    // Textual tripwire: a guard nothing runs is the defect this repo keeps finding.
    let ci = tree_file(".github/workflows/ci.yml");
    assert!(ci.contains("GUARD=scripts/ci/check-test-integrity.mjs"));
    assert!(ci.contains("node \"$GUARD\" --base"));
    assert!(ci.contains("fetch-depth: 0"));
    let hook = tree_file("rust/xtask/git-hooks/pre-push");
    assert!(hook.contains("/debug/xtask\" test-integrity --base"));
    let installer = tree_file("rust/xtask/src/hooks.rs");
    assert!(installer.contains("(\"pre-push\", false)"));
}
