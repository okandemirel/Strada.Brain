//! `tasks/background-executor-git.ts`: git at the project's source root, for the background
//! executor's integration of a run's delivered branches.

use std::rc::Rc;

use sb_js::trim;
use sb_proc::host::{ErrorCode, ExecFileOptions, Host, SystemHost, exec_file};
use sb_rt::{Task, start, yield_now};

use crate::error::{Error, Result};
use crate::fsx;
use crate::re::{fixed, test};

// Branch names a delivery may integrate, and only when a run of ours created them.
fixed!(INTEGRATION_BRANCH_RE, r"^(milestone|feature)\/", "");

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    /// The machine git runs on, in place of this one.
    static HOST: std::cell::RefCell<Option<Rc<dyn Host>>> = const { std::cell::RefCell::new(None) };
}

/// For tests: `host` runs git on this thread.
#[cfg(any(test, feature = "test-hooks"))]
pub fn set_host(host: Option<Rc<dyn Host>>) {
    HOST.set(host);
}

fn host() -> Rc<dyn Host> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(host) = HOST.with_borrow(Clone::clone) {
        return host;
    }
    Rc::new(SystemHost::default())
}

/// git at the source root, off the event loop. Rejects on a non-zero exit, the status in the
/// error's `code`.
pub async fn git_at_root(root: String, args: Vec<String>) -> Result<String> {
    let done: Task<Result<String>> = Task::pending();
    let settle = done.clone();
    let mut argv = vec!["-C".to_owned(), root];
    argv.extend(args);
    let options = ExecFileOptions {
        timeout: 30_000.0,
        windows_hide: true,
        ..ExecFileOptions::default()
    };
    let started = exec_file(&*host(), "git", &argv, options, move |error, stdout, _| {
        settle.settle(match error {
            Some(error) => Err(Error::Git {
                message: error.message,
                code: error.code,
            }),
            None => Ok(stdout.to_string_lossy()),
        });
    });
    if let Err(thrown) = started {
        done.settle(Err(Error::Git {
            message: thrown.to_string(),
            code: ErrorCode::Name(thrown.code().unwrap_or_default().to_owned()),
        }));
    }
    done.await
}

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_owned()).collect()
}

/// `gitAtRoot(root, args)` as an awaited call of this module.
async fn git(root: &str, args: &[&str]) -> Result<String> {
    start(git_at_root(root.to_owned(), words(args))).await
}

/// The local branches that match the integration pattern, by short name.
pub async fn list_integration_branches(root: String) -> Result<Vec<String>> {
    let out = git(
        &root,
        &["for-each-ref", "--format=%(refname)", "refs/heads/"],
    )
    .await?;
    let mut branches = Vec::new();
    for line in out.split('\n') {
        let line = trim(line);
        let branch = line.strip_prefix("refs/heads/").unwrap_or(line);
        if test(&INTEGRATION_BRANCH_RE, branch)? {
            branches.push(branch.to_owned());
        }
    }
    Ok(branches)
}

/// Every file that differs between two commits, relative to `root`, added, changed or removed.
pub async fn files_changed_between(root: String, from: String, to: String) -> Result<Vec<String>> {
    let out = git(
        &root,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--relative",
            &from,
            &to,
        ],
    )
    .await?;
    Ok(out
        .split('\0')
        .filter(|rel| !rel.is_empty())
        .map(str::to_owned)
        .collect())
}

/// What git leaves in its directory while each of these waits for the person to finish it.
const UNFINISHED: [(&str, &str); 5] = [
    ("MERGE_HEAD", "merge"),
    ("rebase-merge", "rebase"),
    ("rebase-apply", "rebase"),
    ("CHERRY_PICK_HEAD", "cherry-pick"),
    ("REVERT_HEAD", "revert"),
];

/// The operation somebody left unfinished in this checkout.
async fn unfinished_operation(root: String) -> Result<Option<&'static str>> {
    for (marker, operation) in UNFINISHED {
        let out = git(&root, &["rev-parse", "--git-path", marker]).await?;
        if fsx::exists(&fsx::resolve(&[&root, trim(&out)])) {
            return Ok(Some(operation));
        }
    }
    Ok(None)
}

/// `git merge --no-ff` of one delivered branch into the checkout. It does not start over an
/// unfinished operation, and it aborts only a merge it started itself.
pub async fn merge_delivered_branch(root: String, branch: String) -> Result<()> {
    if let Some(busy) = start(unfinished_operation(root.clone())).await? {
        return Err(Error::Message(format!(
            "a {busy} is unfinished in {root}; {branch} waits for the next delivery"
        )));
    }
    let merged = git(
        &root,
        &[
            "merge",
            "--no-ff",
            &format!("refs/heads/{branch}"),
            "-m",
            &format!("integrate {branch} (post-delivery)"),
        ],
    )
    .await;
    let Err(error) = merged else {
        return Ok(());
    };
    if start(unfinished_operation(root.clone())).await? == Some("merge") {
        let _ = git(&root, &["merge", "--abort"]).await;
        // The `.catch(...)` between that promise and the await.
        yield_now().await;
    }
    Err(error)
}
