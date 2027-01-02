//! What `cargo xtask test-integrity` reads in Rust: cases, assertions, skips, inline test
//! modules and the Rust baselines (docs/contracts/test-integrity.md). Every source here is
//! invented.

#![allow(clippy::unwrap_used)]

mod checks_common;
mod common;

use common::World;
use xtask::rust_reader::{self, measure};
use xtask::test_integrity::{
    Counts, FileChange, PINS, Pin, PinValue, find_weakening, governed_changes, pin_loosening,
    read_pin, rust_size_pin,
};

fn counts(cases: usize, assertions: usize, skips: usize, commented: usize) -> Counts {
    Counts {
        cases,
        assertions,
        skips,
        commented,
    }
}

#[test]
fn counts_cases_assertions_and_skips_of_a_test_file_and_no_prose() {
    let text = r##"
//! a module that says assert!(x) and #[test]
#[test]
fn a() {
    assert!(true, "#[test] assert!(x)");
    assert_eq!(
        1,
        1
    );
}
#[test]
#[ignore = "why"]
fn b() {}
#[cfg(unix)]
#[test]
fn c() {
    assert_replay(1);
}
"##;
    let commented = concat!("// ", "assert!(gone());\n", "// ", "#[test]\n");
    assert_eq!(
        measure("rust/crates/c/tests/a.rs", &format!("{text}{commented}")),
        counts(3, 3, 2, 2)
    );
}

#[test]
fn counts_only_the_test_code_of_a_source_file() {
    let text = "pub fn f(x: u8) { debug_assert!(x > 0); assert!(x < 9); }\n\
                #[cfg(test)]\nmod tests {\n    #[test]\n    fn t() { assert_eq!(super::f(1), ()); }\n}\n\
                #[cfg(any(test, feature = \"test-hooks\"))]\npub fn hook() { assert!(true); }\n";
    assert_eq!(measure("rust/crates/c/src/a.rs", text), counts(1, 1, 0, 0));
    assert_eq!(measure("rust/crates/c/src/tests.rs", text).assertions, 4);
    assert_eq!(
        measure("rust/crates/c/src/tests_more.rs", text).assertions,
        4
    );
}

fn change(path: &str, before: &str, after: Option<&str>) -> FileChange {
    FileChange {
        path: path.to_owned(),
        before: Some(before.to_owned()),
        after: after.map(str::to_owned),
        removed_assertions: after.map_or(0, |a| rust_reader::rewritten_assertions(path, before, a)),
    }
}

#[test]
fn names_a_removed_case_an_added_ignore_a_deleted_file_and_a_rewritten_assertion() {
    let path = "rust/crates/c/tests/a.rs";
    let two = "#[test]\nfn a() { assert_eq!(f(), 1); }\n#[test]\nfn b() { assert!(g()); }\n";
    let one = "#[test]\n#[ignore]\nfn a() { assert_eq!(\n    f(),\n    2\n); }\n";
    assert_eq!(
        find_weakening(&[change(path, two, Some(one))], false),
        [
            format!("{path}: 1 test case(s) removed"),
            format!("{path}: 1 assertion(s) removed"),
            format!("{path}: 1 skip/only/todo marker(s) added"),
            format!(
                "{path}: 2 existing assertion line(s) rewritten in a commit that changes no source"
            ),
        ]
    );
    assert_eq!(
        find_weakening(&[change(path, two, None)], true),
        [format!("{path}: test file deleted (2 cases, 2 assertions)")]
    );
    // Laid out anew, every assertion is still there.
    let laid = two.replace(
        "assert_eq!(f(), 1)",
        "assert_eq!(\n        f(),\n        1\n    )",
    );
    assert_eq!(
        find_weakening(&[change(path, two, Some(&laid))], false),
        Vec::<String>::new()
    );
}

#[test]
fn a_revert_keeps_the_tests_of_the_head_over_the_code_of_the_parent() {
    let parent = "pub fn f() -> u8 { 1 }\n\n#[cfg(test)]\nmod tests {\n    fn old() {}\n}\n";
    let head = "pub fn f() -> u8 { 2 }\n\n#[cfg(test)]\nmod tests {\n    fn new() {}\n}\n";
    assert_eq!(
        rust_reader::keep_tests(parent, head),
        "pub fn f() -> u8 { 1 }\n\n#[cfg(test)]\nmod tests {\n    fn new() {}\n}\n"
    );
    assert_eq!(rust_reader::keep_tests(parent, "pub fn f() {}\n"), parent);
}

#[test]
fn comments_and_doc_comments_are_no_change_of_the_code() {
    let product = |text: &str| rust_reader::read(text, false).product;
    let plain = "pub fn f() -> u8 { 1 }";
    assert_eq!(
        product(plain),
        product("/// Says so.\n// why\npub fn f() -> u8 {\n 1 }")
    );
    assert_ne!(product(plain), product("pub fn f() -> u8 { 2 }"));
}

/// The value of one pin, and the same text with one thing loosened.
fn loosened(pin: &Pin, before: &str, after: &str) -> Vec<String> {
    let value = |text: &str| read_pin(Some(text), pin);
    pin_loosening(pin, value(before).as_ref(), value(after).as_ref())
}

fn rust_pin(file: &str, name: &str) -> Pin {
    *PINS
        .iter()
        .find(|p| p.name == name && p.file.ends_with(file))
        .unwrap()
}

#[test]
fn refuses_each_rust_baseline_loosened() {
    let lists = [
        ("size_baseline.rs", "SIZE_BASELINE"),
        ("containment_baseline.rs", "BASELINE"),
        ("rust_skip_ratchet_test.rs", "SKIP_BASELINE"),
        ("wall_clock_assertions_test.rs", "WALL_CLOCK_BASELINE"),
        ("wall_clock_assertions_test.rs", "WALL_CLOCK_FROZEN_MARKS"),
    ];
    for (file, name) in lists {
        let pin = rust_pin(file, name);
        let list = |entries: &str| {
            format!("// (\"x\", 9)\npub const {name}: &[(&str, usize)] = &[{entries}];\n")
        };
        let before = list("(\"a.rs\", 2),\n    (\"b.rs\", 1),");
        let at = format!("{} {name}", pin.file);
        assert_eq!(
            loosened(&pin, &before, &list("(\"a.rs\", 3), (\"c.rs\", 1_0)")),
            [
                format!("{at} a.rs 2 -> 3"),
                format!("{at} gained c.rs (10)")
            ]
        );
        assert_eq!(
            loosened(&pin, &before, &list("(\"a.rs\", 1)")),
            Vec::<String>::new()
        );
        // A number that cannot be read is a pin that is gone.
        assert_eq!(
            loosened(&pin, &before, &list("(\"a.rs\", 1 + 5)")),
            [format!("{at} removed")]
        );
    }
    let none = rust_pin("gate_askers_test.rs", "PINNED_NONE");
    assert_eq!(
        loosened(
            &none,
            "const PINNED_NONE: usize = 3;",
            "const PINNED_NONE: usize = 4;"
        ),
        [format!("{} PINNED_NONE 3 -> 4", none.file)]
    );
    let pinned = rust_pin("contracts.rs", "PINNED");
    let counts = |rules: u8, error: &str| {
        format!("pub const PINNED: Counts = Counts {{ rules: {rules},{error} }};")
    };
    assert_eq!(
        loosened(&pinned, &counts(13, " error_rules: 13,"), &counts(12, "")),
        [
            format!("{} PINNED rules 13 -> 12", pinned.file),
            format!("{} PINNED error_rules 13 -> gone", pinned.file),
        ]
    );
}

#[test]
fn the_size_layer_reads_the_rust_baseline() {
    let pin = rust_size_pin();
    let text = "pub const SIZE_BASELINE: &[(&str, usize)] = &[(\"rust/a.rs\", 1200)];";
    assert_eq!(
        read_pin(Some(text), &pin),
        Some(PinValue::Record(vec![("rust/a.rs".to_owned(), 1200.0)]))
    );
}

#[test]
fn the_rust_gates_are_governed_and_their_records_are_not() {
    let paths = [
        "rust/xtask/src/gates.rs",
        "rust/xtask/git-hooks/pre-push",
        "rust/xtask/RECORD-W12-GATE1.md",
        "rust/crates/sb-js/src/lib.rs",
    ]
    .map(str::to_owned);
    assert_eq!(governed_changes(&paths), paths[..2]);
}

/// The command over a repository: a Rust test dropped without a word is refused, and said, passes.
#[test]
fn the_command_refuses_an_unsaid_removal_in_rust() {
    let world = World::new();
    let repo = world.base.join("repo");
    std::fs::create_dir_all(repo.join("rust/crates/c/src")).unwrap();
    let git = |args: &[&str]| {
        let run = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(run.status.success(), "{run:?}");
    };
    let commit = |text: &str, message: &str| {
        std::fs::write(repo.join("rust/crates/c/src/lib.rs"), text).unwrap();
        git(&["add", "rust"]);
        git(&["commit", "-qm", message]);
    };
    let with =
        "pub fn f() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() { assert!(true); }\n}\n";
    git(&["init", "-q", "-b", "main"]);
    commit(with, "one");
    commit("pub fn f() {}\n", "two");
    let check = || {
        std::process::Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["test-integrity", "--base", "HEAD~1", "--head", "HEAD"])
            .current_dir(&repo)
            .output()
            .unwrap()
    };
    let refused = check();
    assert_eq!(refused.status.code(), Some(1));
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(
        said.contains("rust/crates/c/src/lib.rs: 1 test case(s) removed"),
        "{said}"
    );
    commit(with, "back");
    commit(
        "pub fn f() {}\n",
        "four\n\nTest-Weakened: the case asserted nothing about the code under test",
    );
    assert_eq!(check().status.code(), Some(0));
}
