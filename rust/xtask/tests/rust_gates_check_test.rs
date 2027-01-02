//! What the check of the Rust gates found: changes the readers took for something else, and the
//! toolchain and the base the gates and the hook run with. Every source here is invented.

#![allow(clippy::unwrap_used)]

mod common;

use xtask::ratchets::contract_rules::dist_paths;
use xtask::rust_reader::{self, read_const};
use xtask::test_integrity::PinValue;

fn product(text: &str) -> String {
    rust_reader::read(text, false).product
}

#[test]
fn a_doc_comment_of_a_method_or_a_field_is_no_change_of_the_code() {
    let plain = "pub struct S { a: u8 }\nimpl S {\n    pub fn a(&self) -> u8 { self.a }\n}\n";
    let said = "pub struct S {\n    /// The first.\n    a: u8,\n}\nimpl S {\n    //! Of S.\n    \
                /// Reads it.\n    pub fn a(&self) -> u8 { self.a }\n}\n";
    assert_eq!(
        product(&plain.replace("u8 }\nimpl", "u8, }\nimpl")),
        product(said)
    );
    assert_ne!(
        product(plain),
        product(&plain.replace("self.a }", "self.a + 1 }"))
    );
    // Every other attribute is code.
    let marked = plain.replace("    pub fn", "    #[inline]\n    pub fn");
    assert_ne!(product(plain), product(&marked));
}

#[test]
fn an_import_for_the_tests_is_no_change_of_the_code() {
    let plain = "pub fn f() {}\n";
    let with = format!("#[cfg(test)]\nuse crate::a::{{b, c}};\n{plain}");
    assert_eq!(product(plain), product(&with));
    assert_eq!(rust_reader::keep_tests(&with, plain), with);
    assert_eq!(rust_reader::read(&with, false).regions, [(1, 2)]);
}

#[test]
fn a_pin_in_another_notation_is_not_read_as_a_smaller_number() {
    let pin = |value: &str| {
        read_const(
            &format!("const PINNED_NONE: usize = {value};"),
            "PINNED_NONE",
        )
    };
    assert_eq!(pin("1_000usize"), Some(PinValue::Number(1000.0)));
    assert_eq!(pin("3"), Some(PinValue::Number(3.0)));
    for value in ["0x10", "0b11", "0o7"] {
        assert_eq!(pin(value), None, "{value}");
    }
}

#[test]
fn a_path_into_dist_is_followed_from_a_root_of_a_module_and_from_a_function_below() {
    let at = "rust/crates/sb-app/tests/a_test.rs";
    for (source, line) in [
        (
            "fn f() {\n    let root = helpers::paths::repo_root();\n    open(root.join(\"dist/a.js\"));\n}",
            3,
        ),
        (
            "fn f() {\n    let root = std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"../../..\");\n    \
             open(root.join(\"dist/a.js\"));\n}",
            3,
        ),
        (
            "fn f() { open(top().join(\"dist/a.js\")); }\nfn top() -> PathBuf { repo_root().into() }",
            1,
        ),
        (
            "fn f() { open(format!(\"{ROOT}/dist/a.js\")); }\n\
             const ROOT: &str = concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../../..\");",
            1,
        ),
    ] {
        assert_eq!(
            dist_paths(at, source).unwrap(),
            [(line, "dist/a.js".to_owned())],
            "{source}"
        );
    }
    let other = "fn f() { let root = helpers::scratch(); open(root.join(\"dist/a.js\")); }";
    assert_eq!(dist_paths(at, other).unwrap(), []);
}

/// A file whose name says test is left out of the judging of fixes and of the ratchets.
#[test]
fn no_source_of_the_gates_is_named_like_a_test() {
    let root = xtask::support::repository_root();
    let named = xtask::ratchets::files_under(&root, "rust/xtask/src", &rust_reader::is_test_file);
    assert_eq!(named, Vec::<String>::new());
}

/// rustup hands the toolchain of `cargo xtask`, started at the repository root, to every cargo
/// below it, where it goes before `rust/rust-toolchain.toml`.
#[cfg(unix)]
#[test]
fn the_cargo_of_the_gates_takes_the_toolchain_of_the_workspace() {
    let world = common::World::new();
    for name in ["npm", "npx", "node"] {
        common::fake(&world, name, "");
    }
    common::fake(
        &world,
        "cargo",
        r#"echo "$1 with ${RUSTUP_TOOLCHAIN-its own}" >> "$LOG""#,
    );
    world.commit(&[("rust/crates/sb-js/src/lib.rs", Some("\n"))], "one");
    world.write("rust/crates/sb-js/src/lib.rs", "\n\n");
    let other = [("RUSTUP_TOOLCHAIN", "other")];
    world.binary_with(&["gates", "--base", "HEAD"], &other);
    world.binary_with(&["checks"], &other);
    let mut env = world.env.clone();
    env.insert("RUSTUP_TOOLCHAIN".into(), "other".into());
    let test = ["rust/crates/sb-js/src/lib.rs".to_owned()];
    let run = xtask::fix_cargo::run_tests(&env, &world.root, &world.root, &test, &world.root);
    assert!(run.ok, "{}", run.output);
    let calls = world.calls();
    assert!(!calls.contains("with other"), "{calls}");
    // format, lint, tests and checks of the gates; the checks; the tests of a fix commit
    assert_eq!(calls.matches("with its own").count(), 6, "{calls}");
}

/// A new branch is judged from where it left main. While main has no Rust tree, the commits
/// since were written before the rules: CI shows what it finds and does not fail.
#[cfg(unix)]
#[test]
fn the_pre_push_hook_judges_rust_from_a_base_that_has_the_rules() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let world = common::World::new();
    common::fake(&world, "node", "");
    common::fake(&world, "cargo", "exit 1");
    let checker = ("scripts/ci/check-test-integrity.mjs", Some("// checker\n"));
    let before = world.commit(&[checker], "before the port");
    let rust_hook =
        std::fs::read_to_string(common::repository().join("rust/xtask/git-hooks/pre-push"))
            .unwrap();
    let with = world.commit(
        &[
            ("rust/xtask/Cargo.toml", Some("[package]\n")),
            ("rust/xtask/git-hooks/pre-push", Some(&rust_hook)),
        ],
        "the port",
    );
    let push = |base: &str| {
        let mut child = Command::new("sh")
            .arg(common::repository().join("scripts/git-hooks/pre-push"))
            .current_dir(&world.root)
            .env_clear()
            .envs(&world.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let told = format!("refs/heads/x {with} refs/heads/x {base}\n");
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(told.as_bytes()).unwrap();
        drop(stdin);
        child.wait().unwrap().code()
    };
    assert_eq!(push(&before), Some(0));
    assert_eq!(push(&with), Some(1));
}

/// Real git and a real `cargo test` over an invented crate without dependencies.
#[cfg(unix)]
#[test]
fn a_new_module_with_its_tests_guards_the_line_that_declares_it() {
    let mut world = common::World::new();
    for name in ["CARGO_HOME", "RUSTUP_HOME", "HOME"] {
        if let Some(value) = std::env::var_os(name) {
            world.env.insert(name.into(), value);
        }
    }
    let manifest = "[package]\nname = \"c\"\nversion = \"0.0.0\"\nedition = \"2021\"\n";
    world.commit(
        &[
            (
                "rust/Cargo.toml",
                Some("[workspace]\nmembers = [\"crates/c\"]\n"),
            ),
            ("rust/crates/c/Cargo.toml", Some(manifest)),
            ("rust/crates/c/src/lib.rs", Some("pub fn a() {}\n")),
        ],
        "start",
    );
    let module = "pub fn n() -> u8 { 3 }\n#[cfg(test)]\nmod tests {\n    #[test]\n    \
                  fn t() { assert_eq!(super::n(), 3); }\n}\n";
    let declared = "pub fn a() {}\npub mod n;\n";
    let guarded = world.commit(
        &[
            ("rust/crates/c/src/lib.rs", Some(declared)),
            ("rust/crates/c/src/n.rs", Some(module)),
        ],
        "fix: n is three",
    );
    let run = world.binary(&["fix-guarded", "--commits", &guarded]);
    assert_eq!(run.status, 0, "{}{}", run.stdout, run.stderr);
    let said = "rust/crates/c/src/lib.rs reverted: tests are no longer built";
    assert!(run.stdout.contains(said), "{}", run.stdout);

    // A test that the revert itself took out of the file guards nothing.
    let nested = "pub fn a() {}\npub mod n;\npub mod m {\n    pub fn m() -> u8 { 1 }\n    \
                  #[test]\n    fn t() {}\n}\n";
    let idle = world.commit(
        &[("rust/crates/c/src/lib.rs", Some(nested))],
        "fix: m is one",
    );
    let run = world.binary(&["fix-guarded", "--commits", &idle]);
    assert_eq!(run.status, 1, "{}{}", run.stdout, run.stderr);
}
