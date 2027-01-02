//! The gates of `cargo xtask gates` over the Rust workspace, after the ones over the
//! TypeScript tree: format, lint and the tests of the changed packages, and `cargo xtask checks`.

use std::path::Path;
use std::process::Stdio;

use crate::gates::{Action, Gate};
use crate::support::{Env, command, without_git};

/// What of the workspace changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changed {
    /// Anything under `rust/`, or the cargo configuration of the root.
    pub any: bool,
    /// A file that belongs to no one package: every package is tested.
    pub whole: bool,
    /// The changed packages, sorted.
    pub packages: Vec<String>,
}

/// The package a file belongs to: its own folder, or its fixtures.
fn package_of(rest: &str) -> Option<&str> {
    let mut parts = rest.split('/');
    match parts.next()? {
        "xtask" => Some("xtask"),
        "crates" | "fixtures" => parts
            .next()
            .filter(|name| name.starts_with("sb-") || *name == "xtask"),
        _ => None,
    }
}

/// `files` as repository paths, deleted and renamed ones included. A record (`*.md`) changes
/// nothing that is built.
#[must_use]
pub fn changed_packages<'a>(files: impl IntoIterator<Item = &'a str>) -> Changed {
    let mut changed = Changed::default();
    for file in files {
        if file.starts_with(".cargo/") {
            changed.any = true;
            changed.whole = true;
            continue;
        }
        let Some(rest) = file.strip_prefix("rust/") else {
            continue;
        };
        if rest.ends_with(".md") || rest.starts_with("plan/") {
            continue;
        }
        changed.any = true;
        match package_of(rest) {
            Some(package) => changed.packages.push(package.to_owned()),
            None => changed.whole = true,
        }
    }
    changed.packages.sort();
    changed.packages.dedup();
    changed
}

/// The changed files of the workspace since the base, committed or not.
#[must_use]
pub fn changed_rust(cwd: &Path, env: &Env, base: &str) -> Changed {
    let mut files = String::new();
    for range in [format!("{base}...HEAD"), "HEAD".to_owned()] {
        let listed = command("git", &without_git(env))
            .args(["diff", "--name-only", "--no-renames", &range])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success());
        match listed {
            Some(o) => files.push_str(&String::from_utf8_lossy(&o.stdout)),
            // A base that cannot be read leaves nothing out.
            None => {
                return Changed {
                    any: true,
                    whole: true,
                    packages: Vec::new(),
                };
            }
        }
    }
    changed_packages(files.lines())
}

/// The Rust gates in their order. `xtask` is the program that holds the checks.
#[must_use]
pub fn rust_gates(changed: &Changed, xtask: &str) -> Vec<Gate> {
    let cargo = |words: &[&str]| Action::Cargo(words.iter().map(|w| (*w).to_owned()).collect());
    let gate = |name, why: String, action| Gate { name, why, action };
    let mut test = vec!["test".to_owned()];
    let tested = if changed.whole {
        test.push("--workspace".to_owned());
        "the whole workspace".to_owned()
    } else {
        for package in &changed.packages {
            test.extend(["-p".to_owned(), package.clone()]);
        }
        format!("{} changed package(s)", changed.packages.len())
    };
    let mut found = if changed.any {
        vec![
            gate(
                "rust format",
                "rustfmt over the workspace".to_owned(),
                cargo(&["fmt", "--all", "--check"]),
            ),
            gate(
                "rust lint",
                "clippy over the workspace, warnings refused".to_owned(),
                cargo(&[
                    "clippy",
                    "--workspace",
                    "--all-targets",
                    "--",
                    "-D",
                    "warnings",
                ]),
            ),
            gate("rust tests", tested, Action::Cargo(test)),
        ]
    } else {
        ["rust format", "rust lint", "rust tests"]
            .into_iter()
            .map(|name| gate(name, "no Rust file changed".to_owned(), Action::Skip))
            .collect()
    };
    found.push(gate(
        "rust checks",
        "the ratchets and contract checks (cargo xtask checks)".to_owned(),
        Action::Command(vec![xtask.to_owned(), "checks".to_owned()]),
    ));
    found
}
