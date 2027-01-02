//! Detector over the Rust tree for docs/contracts/dist-readers.md (rule dist-reader-says-so)
//! and docs/contracts/wall-clock-assertions.md (rule repo-scan-carries-its-limit).

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use xtask::ratchets::contract_rules::{dist_paths, dist_reader, per_test_limit};
use xtask::ratchets::files_under;
use xtask::rust_reader::is_test_file;
use xtask::support::{CHECK_TESTS, CRATE_CHECK_TESTS};

fn repo() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn test_files() -> Vec<(String, String)> {
    let root = repo();
    files_under(&root, "rust", &is_test_file)
        .into_iter()
        .map(|file| {
            let text = std::fs::read_to_string(root.join(&file)).unwrap();
            (file, text)
        })
        .collect()
}

#[test]
fn every_test_file_that_reads_the_repositorys_dist_asks_for_the_build() {
    let files = test_files();
    assert!(files.len() > 100, "the walk found {}", files.len());
    let findings: Vec<String> = files
        .iter()
        .flat_map(|(file, text)| dist_reader(file, text))
        .collect();
    assert_eq!(findings, Vec::<String>::new());
}

const AT: &str = "rust/crates/sb-app/tests/a_test.rs";

#[test]
fn a_path_into_dist_is_followed_from_every_root() {
    for (source, line, path) in [
        (
            "fn f() {\n    read(repo_root().join(\"dist/index.js\"));\n}",
            2,
            "dist/index.js",
        ),
        (
            "fn f() {\n    let root = repository_root();\n    let built = root.join(\"dist\");\n}",
            3,
            "dist",
        ),
        (
            "const D: &str = concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../../../dist/cli.js\");",
            1,
            "dist/cli.js",
        ),
        (
            "fn top() -> PathBuf {\n    Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"../../..\").canonicalize().unwrap()\n}\nfn f() { open(&top().join(\"dist\").join(\"a.js\")); }",
            4,
            "dist",
        ),
        (
            "fn f() { let root = repo_root(); open(format!(\"{root}/dist/core/{name}.js\")); }",
            1,
            "dist/core",
        ),
        (
            "fn f() { open(format!(\"{}/dist/x.js\", repo_root())); }",
            1,
            "dist/x.js",
        ),
        (
            "fn f() { assert!(Path::new(&repo_root()).join(\"dist\").exists()); }",
            1,
            "dist",
        ),
    ] {
        let found = dist_paths(AT, source).unwrap();
        assert_eq!(
            found.first(),
            Some(&(line, path.to_owned())),
            "{source}: {found:?}"
        );
        assert!(!dist_reader(AT, source).is_empty(), "{source}");
    }
}

#[test]
fn a_dist_of_a_temporary_folder_or_a_reader_that_asks_is_left_alone() {
    for source in [
        "fn f() { let dir = tempdir(); write(dir.path().join(\"dist/index.js\")); }",
        "fn f() { let root = repo_root(); let root = tempdir(); write(root.join(\"dist\")); }",
        "fn f() { open(Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"dist\")); }",
        "fn f() { open(repo_root().join(\"rust/dist\")); }",
        "fn f() { let text = \"repo_root().join(\\\"dist\\\")\"; }",
        "fn f() { assert!(repo_root().join(\"dist/a.js\").exists(), \"run `npm run build` before this test\"); }",
    ] {
        assert_eq!(dist_reader(AT, source), Vec::<String>::new(), "{source}");
    }
}

#[test]
fn no_check_program_has_a_time_limit() {
    let root = repo();
    let mut programs: Vec<String> = CHECK_TESTS
        .iter()
        .map(|test| format!("rust/xtask/tests/{test}.rs"))
        .collect();
    programs.extend(
        CRATE_CHECK_TESTS
            .iter()
            .map(|(package, test)| format!("rust/crates/{package}/tests/{test}.rs")),
    );
    let mut findings = Vec::new();
    for file in &programs {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        findings.extend(per_test_limit(file, &text));
    }
    for file in [".config/nextest.toml", "rust/.config/nextest.toml"] {
        if let Ok(text) = std::fs::read_to_string(root.join(file)) {
            findings.extend(per_test_limit(file, &text));
        }
    }
    assert_eq!(findings, Vec::<String>::new());
}

#[test]
fn a_time_limit_is_found() {
    let attribute = concat!("#[test]\n#[time", "out(100)]\nfn f() {}\n");
    assert!(per_test_limit("rust/xtask/tests/a.rs", attribute).is_some());
    let named = concat!("    #[ntest::time", "out(100)]\n");
    assert!(per_test_limit("rust/xtask/tests/a.rs", named).is_some());
    let nextest = "[profile.default]\nslow-timeout = { period = \"60s\", terminate-after = 2 }\n";
    assert!(per_test_limit("rust/.config/nextest.toml", nextest).is_some());
    assert!(per_test_limit("rust/xtask/tests/a.rs", "#[test]\nfn f() {}\n").is_none());
}
