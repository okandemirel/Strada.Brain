//! `tests/helpers/local-fixtures.ts`: fixtures that never enter the repository, looked for in
//! the gitignored `tests/fixtures/local/` of this checkout or of its main checkout.

use std::path::Path;
use std::process::{Command, Stdio};

use sb_js::path;

pub const LOCAL_FIXTURES_DIR: &str = "tests/fixtures/local";

/// The root of the checkout this crate was built in.
pub fn repo_root() -> String {
    resolve(&[env!("CARGO_MANIFEST_DIR"), "../../.."])
}

/// `path.resolve`, standing where the process stands.
pub(crate) fn resolve(parts: &[&str]) -> String {
    path::resolve(parts, || {
        std::env::current_dir()
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
}

/// The main checkout's root when `repo` is a linked worktree of it.
fn main_checkout_root(repo: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(repo)
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let common = sb_js::trim(&text);
    if path::basename(common) != ".git" {
        return None;
    }
    let root = path::dirname(common);
    (resolve(&[&root]) != resolve(&[repo])).then_some(root)
}

/// [`local_fixture_path`] of the checkout at `repo`.
pub fn local_fixture_path_in(repo: &str, name: &str) -> Option<String> {
    let main = main_checkout_root(repo);
    [Some(repo.to_owned()), main]
        .into_iter()
        .flatten()
        .map(|root| path::join(&[&root, LOCAL_FIXTURES_DIR, name]))
        .find(|candidate| Path::new(candidate).exists())
}

/// The absolute path of `tests/fixtures/local/<name>`, if a checkout holds it.
pub fn local_fixture_path(name: &str) -> Option<String> {
    local_fixture_path_in(&repo_root(), name)
}

/// Why a test that needs `tests/fixtures/local/<name>` did not run.
pub fn missing_local_fixture(name: &str, what: &str) -> String {
    format!("skipped: no {LOCAL_FIXTURES_DIR}/{name} ({what}; gitignored, never committed)")
}
