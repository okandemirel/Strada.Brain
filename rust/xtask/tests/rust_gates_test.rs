//! The Rust gates of `cargo xtask gates`: which packages a change selects and what runs.

#![allow(clippy::unwrap_used)]

mod common;

use xtask::gates::{Action, Gate};
use xtask::rust_gates::{Changed, changed_packages, rust_gates};

fn run(gate: &Gate) -> String {
    match &gate.action {
        Action::Skip => "skip".to_owned(),
        Action::Command(words) => words.join(" "),
        Action::Cargo(words) => format!("cargo {}", words.join(" ")),
        Action::Build => "build".to_owned(),
    }
}

fn lines(changed: &Changed) -> Vec<String> {
    rust_gates(changed, "xtask")
        .iter()
        .map(|g| format!("{}: {}", g.name, run(g)))
        .collect()
}

#[test]
fn tests_the_changed_packages_and_their_fixtures() {
    let changed = changed_packages([
        "rust/crates/sb-web/src/lib.rs",
        "rust/fixtures/sb-js/x/cases.json",
        "rust/xtask/src/gates.rs",
        "rust/crates/sb-web/tests/a.rs",
        "rust/crates/sb-log/RECORD.md",
        "src/a.ts",
    ]);
    assert_eq!(
        lines(&changed),
        [
            "rust format: cargo fmt --all --check",
            "rust lint: cargo clippy --workspace --all-targets -- -D warnings",
            "rust tests: cargo test -p sb-js -p sb-web -p xtask",
            "rust checks: xtask checks",
        ]
    );
}

#[test]
fn a_file_of_no_one_package_selects_the_workspace() {
    for file in ["rust/Cargo.lock", ".cargo/config.toml", "rust/ci/shard.py"] {
        let changed = changed_packages([file]);
        assert_eq!(
            lines(&changed)[2],
            "rust tests: cargo test --workspace",
            "{file}"
        );
    }
}

#[test]
fn a_typescript_change_still_runs_the_rust_checks() {
    assert_eq!(
        lines(&changed_packages(["src/a.ts", "rust/plan/slim/SUMMARY.md"])),
        [
            "rust format: skip",
            "rust lint: skip",
            "rust tests: skip",
            "rust checks: xtask checks",
        ]
    );
}

/// The command itself: the Rust gates run behind the others, cargo in `rust/`.
#[cfg(unix)]
#[test]
fn the_command_runs_the_rust_gates_and_a_failing_one_fails_it() {
    let world = common::World::new();
    for name in ["npm", "npx", "node"] {
        common::fake(&world, name, "");
    }
    common::fake(
        &world,
        "cargo",
        r#"case "$PWD" in */rust) ;; *) exit 3;; esac
[ "$1" != clippy ] || [ -z "$CLIPPY_FAILS" ]"#,
    );
    world.commit(&[("rust/crates/sb-js/src/lib.rs", Some("\n"))], "one");
    world.write("rust/crates/sb-js/src/lib.rs", "\n\n");
    let run = world.binary(&["gates", "--base", "HEAD"]);
    let calls = world.calls();
    for asked in [
        "cargo fmt --all --check",
        "cargo clippy --workspace --all-targets -- -D warnings",
        "cargo test -p sb-js",
    ] {
        assert!(calls.contains(asked), "{asked}\n{calls}\n{}", run.stdout);
    }
    assert!(run.stdout.contains("rust checks"), "{}", run.stdout);
    let refused = world.binary_with(&["gates", "--base", "HEAD"], &[("CLIPPY_FAILS", "1")]);
    assert_eq!(refused.status, 1, "{}", refused.stdout);
    assert!(
        refused.stdout.contains("FAIL  rust lint"),
        "{}",
        refused.stdout
    );
}
