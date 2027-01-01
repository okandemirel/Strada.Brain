//! Three hygiene scans: `src/no-require-in-esm.test.ts`, the homedir scan of
//! `src/tests/hermetic-roots.test.ts`, and `src/security/no-tracked-secrets.test.ts`.

use std::path::Path;

use sb_js::jsre;

use super::{files_under, is_rust_source, text_of};
use crate::support::{Env, git, units};

/// The ESM sources of the Rust tree (the scripts it ships or records with).
#[must_use]
pub fn esm_scripts(root: &Path) -> Vec<String> {
    files_under(root, "rust", &|p| {
        (p.ends_with(".mjs") || p.ends_with(".ts"))
            && !p.ends_with(".test.ts")
            && !p.ends_with(".d.ts")
            && !p.starts_with("rust/fixtures/")
            // The replay tooling is test code, as the original's `.test.ts` is.
            && !p.starts_with("rust/crates/sb-replay/")
    })
}

/// `file:line` of every bare `require(` outside comments and `createRequire`.
#[must_use]
pub fn bare_requires(root: &Path, files: &[String]) -> Vec<String> {
    let mut comment = jsre::fixed(r"^\s*(\/\/|\*|\/\*)", "");
    let mut allowed = jsre::fixed(r"createRequire|_require\(|\brequire\.(resolve|cache)", "");
    let mut require = jsre::fixed(r"\brequire\(", "");
    let mut out = Vec::new();
    for file in files {
        for (i, line) in text_of(root, file).split('\n').enumerate() {
            let line = units(line);
            if !comment.test(&line) && !allowed.test(&line) && require.test(&line) {
                out.push(format!("{file}:{}", i + 1));
            }
        }
    }
    out
}

/// A `.strada` path built from the home directory instead of asking the app home.
/// Between the call and the name: `?`, a closing parenthesis (`Path::new(&home_dir())`) or a
/// conversion (`.unwrap()`, `.as_str()`).
const BUILDS_HOME: &str = r#"\bhome_?dir\(\)(?:\?|\)|\.(?!join\b)\w+\([^()]*\))*(?:\s*,\s*|\.join\(\s*)"\.strada(?![\w-])|"\{[^{}]*\}[/\\]\.strada(?![\w-])[^;]*\bhome_?dir\(\)"#;

/// `file:line` of every source line that builds `<home>/.strada` itself.
#[must_use]
pub fn home_builders(root: &Path) -> Vec<String> {
    let mut builds = jsre::fixed(BUILDS_HOME, "");
    let mut out = Vec::new();
    // The ports of `scripts/` are no source of the product, as `scripts/` is none of `src/`.
    let product = |p: &str| is_rust_source(p) && !p.contains("/src/scripts/");
    for file in files_under(root, "rust", &product) {
        for (i, line) in text_of(root, &file).split('\n').enumerate() {
            if builds.test(&units(line)) {
                out.push(format!("{file}:{}", i + 1));
            }
        }
    }
    out
}

pub const SECRET_SHAPES: [(&str, &str); 5] = [
    (
        "OpenAI-style key",
        r"\bsk-[A-Za-z0-9](?:[A-Za-z0-9_-]{24,})",
    ),
    ("Anthropic key", r"\bsk-ant-[A-Za-z0-9_-]{20,}"),
    ("AWS access key", r"\bAKIA[0-9A-Z]{16}\b"),
    ("GitHub token", r"\bgh[pousr]_[A-Za-z0-9]{30,}"),
    ("Google API key", r"\bAIza[0-9A-Za-z_-]{30,}"),
];

/// Placeholders and fixtures: a test needs a key-shaped string to test with.
pub const ALLOWED: &str =
    r"(?:test|example|placeholder|dummy|fake|sample|xxx|your[_-]?key|<[^>]+>)";

/// Test sources are exempt from the shape scan and only from that.
const IS_TEST_SOURCE: &str =
    r"(?:\.test\.[cm]?[jt]sx?$|__tests__\/|\/fixtures\/|\/tests\/.*\.rs$|_tests?\.rs$)";

/// `git ls-files`: empty lines gone. Without the `GIT_*` of the environment.
pub fn tracked_files(root: &Path, env: &Env) -> crate::support::Result<Vec<String>> {
    Ok(git(root, &crate::support::without_git(env), &["ls-files"])?
        .split('\n')
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect())
}

/// `file: kind` of every tracked file that holds a live-looking key, once each.
#[must_use]
pub fn credentials(root: &Path, files: &[String]) -> Vec<String> {
    let mut exempt = jsre::fixed(IS_TEST_SOURCE, "u");
    let mut allowed = jsre::fixed(ALLOWED, "iu");
    let mut shapes: Vec<_> = SECRET_SHAPES
        .iter()
        .map(|(name, shape)| (*name, jsre::fixed(shape, "u")))
        .collect();
    let mut out: Vec<String> = Vec::new();
    for file in files {
        if exempt.test(&units(file)) {
            continue;
        }
        let Ok(bytes) = std::fs::read(root.join(file)) else {
            continue; // binary, deleted, or unreadable in the working tree
        };
        let body = String::from_utf8_lossy(&bytes);
        if sb_js::len16(&body) > 2_000_000 {
            continue;
        }
        let lines: Vec<Vec<u16>> = body.split('\n').map(units).collect();
        for (name, shape) in &mut shapes {
            if lines.iter().any(|l| shape.test(l) && !allowed.test(l)) {
                let found = format!("{file}: {name}");
                if !out.contains(&found) {
                    out.push(found);
                }
            }
        }
    }
    out
}

/// The tracked env files.
#[must_use]
pub fn env_files(files: &[String]) -> Vec<String> {
    let mut env = jsre::fixed(r"(?:^|\/)\.env(?:$|\.)", "u");
    files
        .iter()
        .filter(|f| env.test(&units(f)))
        .cloned()
        .collect()
}
