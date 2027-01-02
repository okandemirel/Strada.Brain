//! `cargo xtask fix-guarded` over Rust fix commits (docs/contracts/fix-needs-a-red-test.md):
//! real git and a real `cargo test` over an invented workspace without dependencies.

#![allow(clippy::unwrap_used)]
#![cfg(unix)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::World;
use xtask::fix_cargo::{targets, words};

struct Repo {
    dir: PathBuf,
    world: World,
}

impl Repo {
    fn new() -> Self {
        let world = World::new();
        let dir = world.base.join("repo");
        let repo = Self { dir, world };
        repo.write(
            "rust/Cargo.toml",
            "[workspace]\nmembers = [\"crates/c\"]\nresolver = \"2\"\n",
        );
        repo.write(
            "rust/crates/c/Cargo.toml",
            "[package]\nname = \"c\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        );
        repo.write(
            "rust/crates/c/src/lib.rs",
            "pub fn a() -> u8 { 1 }\npub mod b;\n",
        );
        repo.write("rust/crates/c/src/b.rs", "pub fn b() -> u8 { 1 }\n");
        repo.git(&["init", "-q", "-b", "main"]);
        repo.commit("start");
        repo
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn git(&self, args: &[&str]) -> String {
        let run = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .current_dir(&self.dir)
            .output()
            .unwrap();
        assert!(run.status.success(), "{run:?}");
        String::from_utf8_lossy(&run.stdout).trim().to_owned()
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["add", "rust"]);
        self.git(&["commit", "-qm", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// The command's exit code and everything it said.
    fn guard(&self, sha: &str) -> (Option<i32>, String) {
        let run = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(["fix-guarded", "--commits", sha])
            .current_dir(&self.dir)
            .env("TMPDIR", &self.world.base)
            .output()
            .unwrap();
        let said = [run.stdout, run.stderr].concat();
        (
            run.status.code(),
            String::from_utf8_lossy(&said).into_owned(),
        )
    }
}

fn integration(expected: &str) -> String {
    format!("#[test]\nfn t() {{ assert_eq!(c::a(), {expected}); }}\n")
}

#[test]
fn a_rust_fix_is_guarded_by_a_test_that_turns_red_without_it_and_by_no_other() {
    let repo = Repo::new();
    repo.write(
        "rust/crates/c/src/lib.rs",
        "pub fn a() -> u8 { 2 }\npub mod b;\n",
    );
    repo.write("rust/crates/c/tests/t.rs", &integration("2"));
    let guarded = repo.commit("fix: a is two");
    let (code, said) = repo.guard(&guarded);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        said.contains("rust/crates/c/src/lib.rs reverted: tests turn red"),
        "{said}"
    );

    // The test it brings depends on a(), not on the file it fixes.
    repo.write("rust/crates/c/src/b.rs", "pub fn b() -> u8 { 2 }\n");
    repo.write("rust/crates/c/tests/t.rs", &integration("1 + 1"));
    let unguarded = repo.commit("fix(b): b is two");
    let (code, said) = repo.guard(&unguarded);
    assert_eq!(code, Some(1), "{said}");
    assert!(
        said.contains("rust/crates/c/src/b.rs: reverting it leaves rust/crates/c/tests/t.rs green"),
        "{said}"
    );

    repo.write("rust/crates/c/src/b.rs", "pub fn b() -> u8 { 3 }\n");
    let bare = repo.commit("fix(b): b is three");
    let (code, said) = repo.guard(&bare);
    assert_eq!(code, Some(1), "{said}");
    assert!(
        said.contains(
            "touches no test file vitest runs (src/ or tests/) and no Rust test cargo runs"
        ),
        "{said}"
    );

    repo.write("rust/crates/c/src/b.rs", "// why\npub fn b() -> u8 { 3 }\n");
    let comment = repo.commit("fix(b): say why");
    let (code, said) = repo.guard(&comment);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("not judged: exempt"), "{said}");
}

#[test]
fn an_inline_test_guards_its_own_file_and_stays_when_the_file_is_reverted() {
    let repo = Repo::new();
    let file = |value: &str, expected: &str| {
        format!(
            "pub fn b() -> u8 {{ {value} }}\n\n#[cfg(test)]\nmod tests {{\n    #[test]\n    \
             fn t() {{ assert_eq!(super::b(), {expected}); }}\n}}\n"
        )
    };
    repo.write("rust/crates/c/src/b.rs", &file("2", "2"));
    let guarded = repo.commit("fix(b): b is two");
    let (code, said) = repo.guard(&guarded);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        said.contains("rust/crates/c/src/b.rs reverted: tests turn red"),
        "{said}"
    );

    // A test that passes on the parent's code too guards nothing.
    repo.write("rust/crates/c/src/b.rs", &file("1 + 1 + 1", "super::b()"));
    let idle = repo.commit("fix(b): b is three");
    let (code, said) = repo.guard(&idle);
    assert_eq!(code, Some(1), "{said}");
    assert!(
        said.contains("reverting it leaves rust/crates/c/src/b.rs green"),
        "{said}"
    );
}

#[test]
fn a_changed_test_file_names_the_programs_that_hold_it() {
    let world = World::new();
    let write = |file: &str, text: &str| {
        let path = world.base.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("rust/crates/c/src/lib.rs", "");
    write("rust/crates/c/tests/one.rs", "mod shared;\n");
    write(
        "rust/crates/c/tests/two.rs",
        "#[path = \"shared/x.rs\"]\nmod x;\n",
    );
    write("rust/crates/c/tests/three.rs", "");
    write("rust/crates/c/tests/shared/x.rs", "");
    write("rust/crates/c/tests/big/main.rs", "");
    write("rust/crates/c/tests/big/part.rs", "");
    let found = targets(
        Path::new(&world.base),
        &[
            "rust/crates/c/tests/shared/x.rs".to_owned(),
            "rust/crates/c/tests/big/part.rs".to_owned(),
            "rust/crates/c/tests/gone.rs".to_owned(),
            "rust/crates/c/src/lib.rs".to_owned(),
            "src/a.test.ts".to_owned(),
        ],
    );
    assert_eq!(
        words(Path::new(&world.base), "c", &found["c"]),
        [
            "test", "-p", "c", "--lib", "--test", "big", "--test", "one", "--test", "two"
        ]
    );
}
