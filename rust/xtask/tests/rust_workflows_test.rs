//! What `.github/workflows` must go on running for the Rust tree. The workflow files cannot be
//! run from here, so their text is checked.

#![allow(clippy::unwrap_used)]

use std::path::Path;

fn workflow(name: &str) -> String {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.github/workflows")
        .join(name);
    std::fs::read_to_string(file).unwrap()
}

/// One job: from its `  name:` line to the next job or the end.
fn job(text: &str, name: &str) -> String {
    let jobs = text.split_once("\njobs:\n").unwrap().1;
    let mut inside = false;
    let mut out = String::new();
    for line in jobs.lines() {
        let heads = line.starts_with("  ") && !line.starts_with("   ") && !line.starts_with("  #");
        if heads {
            inside = line == format!("  {name}:");
        }
        if inside {
            out.push_str(line);
            out.push('\n');
        }
    }
    assert!(!out.is_empty(), "no job {name}");
    out
}

#[test]
fn verify_judges_the_commits_by_the_rules_of_both_trees() {
    let verify = job(&workflow("ci.yml"), "verify");
    let node = verify.find("node \"$GUARD\" --base \"$BASE_SHA\"").unwrap();
    let rust = verify
        .find("\"$CARGO_TARGET_DIR/debug/xtask\" test-integrity --base \"$BASE_SHA\"")
        .unwrap();
    assert!(node < rust);
    // The checker is the base's, not the pushed one.
    assert!(verify.contains("git archive \"$BASE_SHA\" rust | tar -x -C \"$CHECKER\""));
    // It gates wherever the base has a checker to judge with.
    assert!(verify.contains("GATES=true\n"));
    assert!(verify.contains("[ \"$GATES\" = true ] && exit 1\n"));
    assert!(verify.contains("cargo run -q -p xtask -- -C . audit-gate"));
    assert!(verify.contains("cargo run -q -p xtask -- -C web-portal audit-gate"));
    assert!(!verify.contains("continue-on-error"));
}

#[test]
fn the_rust_tree_is_formatted_linted_checked_and_tested() {
    let ci = workflow("ci.yml");
    let checks = job(&ci, "rust-checks");
    for command in [
        "npm ci",
        "cargo fmt --all --check",
        "cargo clippy --workspace --all-targets -- -D warnings",
        "cargo run -q -p xtask -- -C . checks",
    ] {
        assert!(checks.contains(command), "{command}");
    }
    let tests = job(&ci, "rust-test");
    assert!(tests.contains("part: [0, 1, 2, 3]"));
    assert!(tests.contains("python3 ci/shard.py ${{ matrix.part }} 4"));
    assert!(!checks.contains("continue-on-error") && !tests.contains("continue-on-error"));
}

#[test]
fn the_release_smoke_also_drives_the_native_program() {
    let smoke = job(&workflow("ci.yml"), "native-smoke");
    assert!(smoke.contains("cargo build -p sb-app -p sb-devtools --bin strada --bin strada-dev"));
    assert!(smoke.contains("npm run build"));
    assert!(smoke.contains("STRADA_ENGINE: rust"));
    assert!(smoke.contains(
        "STRADA_DEV_BINARY=\"$PWD/rust/target/debug/strada\" rust/target/debug/strada-dev cli-release-smoke"
    ));
    assert!(!smoke.contains("continue-on-error"));
}

#[test]
fn nothing_is_built_when_there_is_nothing_to_publish() {
    let publish = workflow("publish-npm.yml");
    let plan = job(&publish, "plan");
    for part in [
        "publish: ${{ steps.plan.outputs.publish }}",
        "version: ${{ steps.plan.outputs.version }}",
        "Run this workflow on main",
        "does not match package.json version",
        "is not the Version Bump commit",
        "Nothing to publish",
    ] {
        assert!(plan.contains(part), "{part}");
    }
    let native = job(&publish, "native");
    assert!(native.contains("needs: plan\n    if: needs.plan.outputs.publish == 'true'\n"));
}

#[test]
fn a_failed_native_build_stops_the_package() {
    let publish = job(&workflow("publish-npm.yml"), "publish");
    // No `if:` of its own: it is skipped when `native` is skipped or has failed.
    assert!(publish.contains("needs: [plan, native]\n"));
    assert!(!publish.contains("\n    if:"));
    // Why it waits: the package it installs back must fetch the native program.
    assert!(publish.contains("The install did not fetch the native program."));
    assert!(publish.contains("STRADA_ENGINE=rust npm install -g"));
    assert!(
        publish.contains("verify-installed-shrinkwrap \"$PREFIX/lib/node_modules/strada-brain\"")
    );
}
