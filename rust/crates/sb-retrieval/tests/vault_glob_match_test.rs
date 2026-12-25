//! `src/vault/glob-match.test.ts`.

#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use sb_js::JsString;
use sb_retrieval::vault::glob_match::{MAX_PATH_GLOB_LENGTH, compile_path_glob};

#[test]
fn compile_path_glob_cases() {
    let cases: [(&str, &str, bool); 15] = [
        ("*.cs", "Player.cs", true),
        ("*.cs", "Assets/Player.cs", false),
        ("Assets/*.cs", "Assets/Player.cs", true),
        ("src/**/*.ts", "src/a/b/c.ts", true),
        ("src/**/*.ts", "src/a.ts", true),
        ("src/**/*.ts", "lib/a.ts", false),
        ("src/**", "src/a/b.md", true),
        ("**/*.md", "notes/x.md", true),
        ("**/*.md", "x.md", true),
        ("?.cs", "A.cs", true),
        ("?.cs", "AB.cs", false),
        // regex metacharacters are literal
        ("a.b(c)+[d].md", "a.b(c)+[d].md", true),
        ("a.b", "axb", false),
        ("", "", true),
        ("", "a", false),
    ];
    for (glob, path, expected) in cases {
        let compiled = compile_path_glob(&JsString::from(glob)).unwrap();
        assert_eq!(
            compiled.matches(&JsString::from(path)),
            expected,
            "{glob} against {path}"
        );
    }
}

/// MEM-8: the RegExp the original replaced took 34 s on one 63-character path.
#[test]
fn stays_linear_on_many_star_globs_that_made_the_old_regexp_backtrack() {
    let glob = JsString::from("*a*a*a*a*a*a*a*a*a*a*a*a*b");
    let path = JsString::from("a".repeat(63));
    let matches = compile_path_glob(&glob).unwrap();
    let started = Instant::now();
    for _ in 0..200 {
        assert!(!matches.matches(&path));
    }
    assert!(started.elapsed() < Duration::from_millis(500));
}

#[test]
fn refuses_a_glob_longer_than_the_cap() {
    let glob = JsString::from("*".repeat(MAX_PATH_GLOB_LENGTH + 1));
    let error = compile_path_glob(&glob).err().unwrap();
    assert!(error.to_string().contains("too long"), "{error}");
}
