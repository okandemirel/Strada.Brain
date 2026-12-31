//! The pre-push hook runs the checker as it is at the base, not as the push left it
//! (docs/contracts/governance.md). cargo is a fake: the "checker" it builds says which source it
//! was built from and with which arguments it ran.

#![allow(clippy::unwrap_used)]
#![cfg(unix)]

mod common;

use std::io::Write;
use std::process::{Command, Stdio};

use common::{Said, World};

const ZERO: &str = "0000000000000000000000000000000000000000";

/// Builds a program that prints the source's mark; `FAIL` in a mark fails the check.
const CARGO: &str = r#"mkdir -p "$CARGO_TARGET_DIR/debug"
mark=$(cat xtask/mark)
printf '#!/bin/sh\necho "%s $*"\ncase "%s" in *FAIL*) exit 1;; esac\n' "$mark" "$mark" > "$CARGO_TARGET_DIR/debug/xtask"
chmod 755 "$CARGO_TARGET_DIR/debug/xtask""#;

fn world() -> World {
    let world = World::new();
    common::fake(&world, "cargo", CARGO);
    world
}

fn checker(mark: &str) -> [(&'static str, Option<&str>); 2] {
    [
        ("rust/xtask/Cargo.toml", Some("[package]\n")),
        ("rust/xtask/mark", Some(mark)),
    ]
}

fn push(world: &World, local: &str, remote: &str) -> Said {
    let hook = common::repository().join("rust/xtask/git-hooks/pre-push");
    let mut child = Command::new("sh")
        .arg(hook)
        .current_dir(&world.root)
        .env_clear()
        .envs(&world.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A hook that lets the push through at once may be gone before it is told what is pushed.
    let told = writeln!(
        child.stdin.take().unwrap(),
        "refs/heads/x {local} refs/heads/x {remote}"
    );
    assert!(told.is_ok() || child.wait().unwrap().success());
    let run = child.wait_with_output().unwrap();
    Said {
        status: run.status.code().unwrap(),
        stdout: String::from_utf8_lossy(&run.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&run.stderr).into_owned(),
    }
}

#[test]
fn runs_the_checker_of_the_base_commit_not_the_one_the_push_brought() {
    let world = world();
    let base = world.commit(&checker("base"), "chore: base");
    let head = world.commit(&checker("loosened"), "chore: head");
    let said = push(&world, &head, &base);
    assert_eq!(said.status, 0, "{}", said.stderr);
    assert_eq!(
        said.stdout,
        format!("base test-integrity --base {base} --head {head}\n")
    );
    // The directory the base was unpacked into is gone.
    assert_eq!(
        std::fs::read_dir(world.base.join("tmp")).unwrap().count(),
        0
    );
}

#[test]
fn fails_the_push_when_the_base_checker_refuses_it() {
    let world = world();
    let base = world.commit(&checker("base FAIL"), "chore: base");
    let head = world.commit(&checker("loosened"), "chore: head");
    assert_eq!(push(&world, &head, &base).status, 1);
}

#[test]
fn uses_the_checkouts_checker_when_the_base_has_none() {
    let world = world();
    let base = world.commit(&[("a", Some("a"))], "chore: before the guard");
    let head = world.commit(&checker("checkout"), "chore: head");
    let said = push(&world, &head, &base);
    assert_eq!(said.status, 0, "{}", said.stderr);
    assert!(
        said.stdout.starts_with("checkout test-integrity"),
        "{}",
        said.stdout
    );
}

#[test]
fn lets_a_checkout_without_the_guard_and_a_deleted_ref_through() {
    let world = world();
    let head = world.commit(&[("a", Some("a"))], "chore: no guard");
    let said = push(&world, &head, ZERO);
    assert_eq!(said.status, 0);
    assert!(
        said.stderr
            .contains("is not in this checkout; CI will check the push")
    );
    world.commit(&checker("FAIL"), "chore: guard");
    assert_eq!(push(&world, ZERO, &head).status, 0);
}
