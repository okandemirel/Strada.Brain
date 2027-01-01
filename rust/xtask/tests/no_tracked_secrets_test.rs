//! `src/security/no-tracked-secrets.test.ts`: no tracked file carries a live credential.

#![allow(clippy::unwrap_used)]

mod checks_common;
mod common;

use common::World;
use sb_js::jsre;
use xtask::ratchets::hygiene::{ALLOWED, SECRET_SHAPES, credentials, env_files, tracked_files};

fn tracked() -> Vec<String> {
    let env = std::env::vars_os().collect();
    tracked_files(&checks_common::repository(), &env).unwrap()
}

#[test]
fn finds_no_live_looking_key_in_any_tracked_file() {
    assert_eq!(
        credentials(&checks_common::repository(), &tracked()),
        Vec::<String>::new()
    );
}

#[test]
fn tracks_no_env_file_except_the_example() {
    assert_eq!(env_files(&tracked()), [".env.example"]);
}

#[test]
fn would_have_caught_the_backups_that_leaked() {
    let key = ["KIMI_API_KEY=\"sk-", "kimi-", &"a1B2c3D4e5".repeat(5), "\""].concat();
    let units: Vec<u16> = key.encode_utf16().collect();
    assert!(
        SECRET_SHAPES
            .iter()
            .any(|(_, s)| jsre::fixed(s, "u").test(&units))
    );
    assert!(!jsre::fixed(ALLOWED, "iu").test(&units));
}

#[test]
fn does_not_fail_on_a_fixture_that_needs_a_key_shaped_string() {
    let fixture: Vec<u16> = "providerKeys={{ kimi: 'sk-kimi-test' }}"
        .encode_utf16()
        .collect();
    assert!(jsre::fixed(ALLOWED, "iu").test(&fixture));
}

#[test]
fn a_planted_key_and_env_file_are_found() {
    let world = World::new();
    let key = ["sk-", &"a1B2c3D4e5".repeat(4)].concat();
    let line = format!("const k = \"{key}\";\n");
    world.commit(
        &[
            ("src/a.ts", Some(&line)),
            ("rust/crates/sb-x/tests/a.rs", Some(&line)),
            (".env.backup", Some("A=1\n")),
        ],
        "plant",
    );
    let files = tracked_files(&world.root, &world.env).unwrap();
    assert_eq!(
        credentials(&world.root, &files),
        ["src/a.ts: OpenAI-style key"]
    );
    assert_eq!(env_files(&files), [".env.backup"]);
}
