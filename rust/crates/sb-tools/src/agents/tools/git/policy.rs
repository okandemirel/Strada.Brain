//! What keeps the files on the sensitive-file blocklist out of what git stages and prints.

use std::future::Future;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_proc::host::Host;
use sb_rt::start;
use sb_security::security::path_guard::is_sensitive_path;

use super::super::js;
use super::runner::{GitResult, argv, run_git};

/// The paths in NUL-separated, repository-relative git output that the blocklist covers, each
/// once, in the order first seen.
pub(super) fn sensitive_names(nul_separated: &str, root: &str) -> Result<Vec<String>, AppError> {
    let mut found: Vec<String> = Vec::new();
    for name in nul_separated.split('\0').filter(|name| !name.is_empty()) {
        if is_sensitive_path(&js::resolve(&[root, name])).map_err(js::js_error)?
            && !found.iter().any(|seen| seen == name)
        {
            found.push(name.to_owned());
        }
    }
    Ok(found)
}

/// Repository-relative names of the files a `git diff` with these arguments covers.
pub(super) fn diff_names(
    host: Rc<dyn Host>,
    args: Vec<String>,
    cwd: String,
) -> impl Future<Output = Result<GitResult, AppError>> {
    // diff.relative would hide changes outside cwd from this listing, not from a commit.
    let mut all = argv([
        "-c",
        "diff.relative=false",
        "diff",
        "--name-only",
        "--no-renames",
        "-z",
    ]);
    all.extend(args);
    run_git(host, all, cwd, None)
}

/// The lease manager's own files at a lease's top level. They are on the blocklist so the
/// agent cannot forge them, and a commit leaves them out by these exact paths.
pub(super) const LEASE_SIDECAR_FILES: [&str; 2] =
    [".strada-lease-owner.json", ".strada-lease-seed.json"];

#[allow(clippy::disallowed_methods)] // An object id is ASCII: the pattern counts either.
fn is_object_id(id: &str) -> bool {
    (40..=64).contains(&id.len()) && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Why `reference` is not a diff between commits, or `None` when it is.
pub(super) async fn not_a_commit_range(
    host: Rc<dyn Host>,
    reference: JsString,
    cwd: String,
) -> Result<Option<JsString>, AppError> {
    let shown = reference.to_string_lossy();
    let parsed = start(run_git(
        host.clone(),
        argv(["rev-parse", &shown, "--"]),
        cwd.clone(),
        None,
    ))
    .await?;
    if parsed.exit_code != 0 {
        let stderr = sb_js::trim(&parsed.stderr);
        return Ok(Some(JsString::from(
            if stderr.is_empty() {
                format!("git rev-parse failed (exit {})", parsed.exit_code)
            } else {
                stderr.to_owned()
            }
            .as_str(),
        )));
    }
    let ids: Vec<&str> = parsed
        .stdout
        .split('\n')
        .map(|line| {
            let line = sb_js::trim(line);
            line.strip_prefix('^').unwrap_or(line)
        })
        .filter(|line| !line.is_empty() && *line != "--")
        .collect();
    let commits = if !ids.is_empty() && ids.iter().all(|id| is_object_id(id)) {
        let mut args = argv(["rev-parse"]);
        args.extend(ids.iter().map(|id| format!("{id}^{{commit}}")));
        args.push("--".to_owned());
        Some(start(run_git(host, args, cwd, None)).await?)
    } else {
        None
    };
    if commits.is_some_and(|commits| commits.exit_code == 0) {
        return Ok(None);
    }
    let mut why = JsString::from("'");
    why.push(&reference);
    why.push_str(
        "' does not name commits; git_diff compares commits only. \
         Give the commit as 'ref' and the file as 'path', not a '<rev>:<path>' or an object id.",
    );
    Ok(Some(why))
}
