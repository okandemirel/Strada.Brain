//! `agents/multi/lease-head-log.ts`: what a checkout's HEAD reflog says.

use std::collections::HashSet;

use sb_js::number::{number_to_string, to_number};
use sb_js::{JsError, trim};
use sb_rt::start;

use super::git::{params, words};
use super::workspace_lease_manager::{WorkspaceCommandParams, WorkspaceCommandRunner};
use crate::error::Result;
use crate::re::{fixed, test};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadMove {
    pub sha: String,
    pub author_email: String,
    /// What git wrote about the move; empty for the checkout `git worktree add` made.
    pub subject: String,
}

/// Newest first; empty when there is no reflog to read.
pub async fn read_head_log(
    run: WorkspaceCommandRunner,
    checkout: String,
    timeout_ms: f64,
) -> Result<Vec<HeadMove>> {
    let log = run(WorkspaceCommandParams {
        max_output: Some(16.0 * 1024.0 * 1024.0),
        ..params(
            &[
                "-C",
                &checkout,
                "log",
                "-g",
                "--format=%H%x00%ae%x00%gs",
                "HEAD",
            ],
            &checkout,
            timeout_ms,
        )
    })
    .await?;
    if log.exit_code != 0 {
        return Ok(Vec::new());
    }
    Ok(log
        .stdout
        .split('\n')
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut fields = line.split('\0');
            let mut next = || fields.next().unwrap_or("").to_owned();
            HeadMove {
                sha: next(),
                author_email: next(),
                subject: next(),
            }
        })
        .collect())
}

fixed!(
    WROTE_ACTION,
    r"^(commit|cherry-pick|revert|am)\b|\((pick|reword|squash|fixup|continue|merge)\)$",
    ""
);

/// A move that wrote a new commit, by what git writes for each. Anything else, a fast-forward
/// included, only pointed HEAD at a commit that already existed.
pub fn wrote_a_commit(subject: &str) -> std::result::Result<bool, JsError> {
    let (action, what) = subject.split_once(": ").unwrap_or((subject, ""));
    if what == "fast-forward" {
        return Ok(false);
    }
    Ok(test(&WROTE_ACTION, action)? || what.starts_with("Merge made by"))
}

/// Whether every one of `shas` was made in `checkout`. False when the reflog does not say so,
/// because the commit may be the user's.
pub async fn all_made_in(
    run: WorkspaceCommandRunner,
    checkout: String,
    shas: Vec<String>,
    timeout_ms: f64,
) -> Result<bool> {
    let log = start(read_head_log(run, checkout, timeout_ms)).await?;
    let mut made = HashSet::new();
    for head_move in log {
        if wrote_a_commit(&head_move.subject)? {
            made.insert(head_move.sha);
        }
    }
    Ok(shas.iter().all(|sha| made.contains(sha)))
}

/// Whether everything the lease holds past `baseline` and the project's HEAD was made in it.
pub async fn lease_holds_only_its_own(
    run: WorkspaceCommandRunner,
    project_root: String,
    workspace_path: String,
    baseline: String,
    timeout_ms: f64,
) -> Result<bool> {
    let head = run(params(
        &["-C", &project_root, "rev-parse", "--verify", "HEAD"],
        &project_root,
        timeout_ms,
    ))
    .await?;
    if head.exit_code != 0 {
        return Ok(false);
    }
    let past = run(params(
        &[
            "-C",
            &workspace_path,
            "rev-list",
            "HEAD",
            "--not",
            &baseline,
            trim(&head.stdout),
        ],
        &workspace_path,
        timeout_ms,
    ))
    .await?;
    if past.exit_code != 0 {
        return Ok(false);
    }
    let shas = words(&past.stdout).into_iter().map(str::to_owned).collect();
    start(all_made_in(run, workspace_path, shas, timeout_ms)).await
}

/// The environment that makes git start a new worktree's HEAD reflog, appended to any config
/// already passed this way.
pub fn reflog_on_env() -> Vec<(String, Option<String>)> {
    reflog_env(
        sb_log::runtime_paths::env_vars()
            .into_iter()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    Some(v.to_string_lossy().into_owned()),
                )
            })
            .collect(),
    )
}

/// [`reflog_on_env`] over `env` as the process's environment.
pub fn reflog_env(mut env: Vec<(String, Option<String>)>) -> Vec<(String, Option<String>)> {
    let count = env
        .iter()
        .find(|(k, _)| k == "GIT_CONFIG_COUNT")
        .and_then(|(_, v)| v.as_deref())
        .map_or(0.0, to_number);
    let at = if count.is_nan() { 0.0 } else { count };
    let mut set = |key: String, value: String| match env.iter_mut().find(|(k, _)| *k == key) {
        Some(entry) => entry.1 = Some(value),
        None => env.push((key, Some(value))),
    };
    set("GIT_CONFIG_COUNT".to_owned(), number_to_string(at + 1.0));
    let at = number_to_string(at);
    set(
        format!("GIT_CONFIG_KEY_{at}"),
        "core.logAllRefUpdates".to_owned(),
    );
    set(format!("GIT_CONFIG_VALUE_{at}"), "true".to_owned());
    env
}
