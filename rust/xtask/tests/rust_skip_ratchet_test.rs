//! The tree layer of docs/contracts/test-integrity.md over the Rust tree: no test is newly
//! ignored, and no commented-out case or assertion lies in a test file.

#![allow(clippy::unwrap_used)]

use sb_testkit::tests::helpers::local_fixtures::repo_root;
use sb_testkit::tests::helpers::publishable_files::publishable_files;
use xtask::rust_reader;

/// `#[ignore]`d tests per file. Lower a count when a test runs again; delete its line at zero.
/// Never raise one, never add one.
const SKIP_BASELINE: &[(&str, usize)] = &[
    ("rust/crates/sb-app/tests/w10_swt1_replay.rs", 1),
    ("rust/crates/sb-browser/tests/live.rs", 2),
    ("rust/crates/sb-browser/tests/tool.rs", 5),
    ("rust/crates/sb-net/tests/f1_diff_node_env_proxy.rs", 1),
    ("rust/crates/sb-providers/tests/w3_prv5_replay.rs", 1),
    ("rust/crates/sb-retrieval/tests/bench.rs", 1),
    ("rust/crates/sb-retrieval/tests/hnsw_performance_test.rs", 3),
    (
        "rust/crates/sb-retrieval/tests/w4_vaults_replay_world.rs",
        1,
    ),
];

/// The Rust files of the checkout, with their text.
fn rust_files() -> Vec<(String, String)> {
    let root = repo_root();
    publishable_files(&root)
        .unwrap()
        .into_iter()
        .filter(|f| f.starts_with("rust/") && rust_reader::is_rust(f))
        .filter_map(|f| {
            let text = std::fs::read_to_string(std::path::Path::new(&root).join(&f)).ok()?;
            Some((f, text))
        })
        .collect()
}

#[test]
fn no_rust_file_gained_an_ignored_test_and_the_baseline_is_lowered_when_one_runs_again() {
    let found: Vec<(String, usize)> = rust_files()
        .into_iter()
        .filter_map(|(file, text)| {
            let ignored = rust_reader::read(&text, rust_reader::is_test_file(&file)).ignored;
            (ignored > 0).then_some((file, ignored))
        })
        .collect();
    let pinned: Vec<(String, usize)> = SKIP_BASELINE
        .iter()
        .map(|(f, n)| ((*f).to_owned(), *n))
        .collect();
    assert_eq!(found, pinned);
}

#[test]
fn no_rust_test_file_holds_a_commented_out_case_or_assertion() {
    let held: Vec<String> = rust_files()
        .into_iter()
        .filter(|(file, _)| rust_reader::is_test_file(file))
        .filter(|(file, text)| rust_reader::measure(file, text).commented > 0)
        .map(|(file, _)| file)
        .collect();
    assert_eq!(held, Vec::<String>::new());
}
