//! `scripts/git-hooks/`, the hooks `npm install` puts in place, also see the Rust code. npx,
//! node and cargo are fakes.

#![allow(clippy::unwrap_used)]
#![cfg(unix)]

mod common;

use std::io::Write;
use std::process::{Command, Stdio};

use common::{Said, World};

const ZERO: &str = "0000000000000000000000000000000000000000";

/// The checker the Rust hook builds: it says what it was asked and fails when `$RUST_FAILS`.
const CARGO: &str = r#"case "$1" in fmt) echo "cargo $*"; [ -z "$RUST_FAILS" ]; exit;; esac
mkdir -p "$CARGO_TARGET_DIR/debug"
printf '#!/bin/sh\necho "xtask $*"\n[ -z "$RUST_FAILS" ]\n' > "$CARGO_TARGET_DIR/debug/xtask"
chmod 755 "$CARGO_TARGET_DIR/debug/xtask""#;

fn world() -> World {
    let world = World::new();
    common::fake(&world, "cargo", CARGO);
    common::fake(&world, "node", r#"echo "node $*""#);
    common::fake(&world, "npx", r#"echo "npx $*""#);
    world
}

fn hook(world: &World, name: &str, told: &str, fails: bool) -> Said {
    let mut command = Command::new("sh");
    command
        .arg(common::repository().join("scripts/git-hooks").join(name))
        .current_dir(&world.root)
        .env_clear()
        .envs(&world.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if fails {
        command.env("RUST_FAILS", "1");
    }
    let mut child = command.spawn().unwrap();
    let written = child.stdin.take().unwrap().write_all(told.as_bytes());
    assert!(written.is_ok() || name == "pre-commit");
    let run = child.wait_with_output().unwrap();
    Said {
        status: run.status.code().unwrap(),
        stdout: String::from_utf8_lossy(&run.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&run.stderr).into_owned(),
    }
}

#[test]
fn the_pre_push_hook_runs_both_checkers_and_either_stops_the_push() {
    let world = world();
    let rust_hook =
        std::fs::read_to_string(common::repository().join("rust/xtask/git-hooks/pre-push"))
            .unwrap();
    let head = world.commit(
        &[
            ("scripts/ci/check-test-integrity.mjs", Some("// checker\n")),
            ("rust/xtask/Cargo.toml", Some("[package]\n")),
            ("rust/xtask/git-hooks/pre-push", Some(&rust_hook)),
        ],
        "one",
    );
    let told = format!("refs/heads/x {head} refs/heads/x {head}\n");
    let passed = hook(&world, "pre-push", &told, false);
    assert_eq!(passed.status, 0, "{}{}", passed.stdout, passed.stderr);
    assert!(passed.stdout.contains("node "), "{}", passed.stdout);
    let asked = format!("xtask test-integrity --base {head} --head {head}");
    assert!(passed.stdout.contains(&asked), "{}", passed.stdout);
    assert_eq!(hook(&world, "pre-push", &told, true).status, 1);
    let deleting = format!("(delete) {ZERO} refs/heads/x {head}\n");
    assert_eq!(hook(&world, "pre-push", &deleting, true).status, 0);
}

#[test]
fn the_pre_commit_hook_checks_the_format_of_staged_rust() {
    let world = world();
    world.commit(&[("a.txt", Some("a\n"))], "one");
    let quiet = hook(&world, "pre-commit", "", true);
    assert_eq!((quiet.status, quiet.stdout.as_str()), (0, ""));
    world.write("rust/crates/c/src/lib.rs", "fn f() {}\n");
    world.git(&["add", "rust"]);
    assert_eq!(hook(&world, "pre-commit", "", false).status, 0);
    let refused = hook(&world, "pre-commit", "", true);
    assert_eq!(refused.status, 1, "{}", refused.stdout);
    assert!(
        refused.stdout.contains("cargo fmt --all --check"),
        "{}",
        refused.stdout
    );
}

#[test]
fn both_pre_commit_hooks_say_the_same() {
    let read = |path: &str| std::fs::read_to_string(common::repository().join(path)).unwrap();
    assert_eq!(
        read("scripts/git-hooks/pre-commit"),
        read("rust/xtask/git-hooks/pre-commit")
    );
}
