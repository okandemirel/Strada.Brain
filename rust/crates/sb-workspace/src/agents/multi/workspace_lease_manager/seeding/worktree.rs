//! Seed a git-worktree lease: the checkout, its submodules, then the project's uncommitted state.

use std::rc::Rc;

use sb_js::{path, trim};
use sb_log::logger::{Meta, MetaValue, get_logger_safe};
use sb_rt::{start, yield_now};

use super::super::super::git::{clip, params};
use super::super::super::lease_head_log::reflog_on_env;
use super::super::super::lease_repository_top::is_below_repository_top;
use super::super::super::lease_seed_revision::read_head;
use super::super::super::lease_seed_sync::{UncommittedSeed, sync_uncommitted_state};
use super::super::WorkspaceCommandParams;
use super::super::commit::write::discard_worktree;
use super::super::manager::Inner;
use super::super::path_filter::DERIVED_COPY_EXCLUDES;
use crate::error::{Error, Result};
use crate::fsx;

pub(in super::super) async fn can_use_git_worktree(inner: Rc<Inner>) -> Result<bool> {
    let root = &inner.project_root;
    if is_below_repository_top(root)? {
        return Ok(false);
    }
    let result = (inner.command_runner)(params(
        &["-C", root, "rev-parse", "--is-inside-work-tree"],
        root,
        inner.worktree_timeout_ms,
    ))
    .await?;
    Ok(result.exit_code == 0 && trim(&result.stdout) == "true")
}

pub(in super::super) async fn create_git_worktree(
    inner: Rc<Inner>,
    workspace_path: String,
) -> Result<Option<String>> {
    fsx::make_dirs(&path::dirname(&workspace_path))?;
    let root = inner.project_root.clone();
    let result = (inner.command_runner)(WorkspaceCommandParams {
        // The lease's reflog says which commits it made.
        env: Some(reflog_on_env()),
        ..params(
            &[
                "-C",
                &root,
                "worktree",
                "add",
                "--detach",
                &workspace_path,
                "HEAD",
            ],
            &root,
            inner.worktree_timeout_ms,
        )
    })
    .await?;

    if result.exit_code != 0 {
        let stderr = trim(&result.stderr);
        return Err(Error::Message(if stderr.is_empty() {
            "git worktree add failed".to_owned()
        } else {
            stderr.to_owned()
        }));
    }

    let checked_out = start(read_head(
        inner.command_runner.clone(),
        workspace_path.clone(),
    ))
    .await;
    start(init_submodules(inner.clone(), workspace_path.clone())).await?;
    let filter = inner.clone();
    let synced = start(sync_uncommitted_state(UncommittedSeed {
        run: inner.command_runner.clone(),
        project_root: inner.project_root.clone(),
        lease_root: inner.lease_root.clone(),
        workspace_path: workspace_path.clone(),
        timeout_ms: inner.worktree_timeout_ms,
        leaves_out: Rc::new(move |segment: &str| {
            filter.fallback_excludes.contains(segment) || DERIVED_COPY_EXCLUDES.contains(&segment)
        }),
    }))
    .await;
    // `.catch(async (err) => { await discardWorktree; throw err })`.
    let synced = match synced {
        Ok(()) => Ok(()),
        Err(error) => {
            start(async move {
                start(discard_worktree(inner, workspace_path)).await?;
                Err::<(), _>(error)
            })
            .await
        }
    };
    yield_now().await;
    synced?;
    Ok(checked_out)
}

/// Check out the project's submodules inside the fresh worktree. A failure is logged: a
/// submodule that cannot be fetched degrades the workspace, it does not kill the task.
async fn init_submodules(inner: Rc<Inner>, workspace_path: String) -> Result<()> {
    if !fsx::exists(&path::join(&[&inner.project_root, ".gitmodules"])) {
        return Ok(());
    }
    let result = (inner.command_runner)(params(
        &[
            "-C",
            &workspace_path,
            // Git refuses a local submodule over the `file` transport unless the command line
            // allows it.
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "--init",
            "--recursive",
        ],
        &workspace_path,
        inner.submodule_timeout_ms,
    ))
    .await?;

    if result.exit_code != 0 {
        let meta: Meta = [
            ("workspacePath", MetaValue::from(workspace_path.as_str())),
            ("stderr", MetaValue::from(clip(&result.stderr, 500))),
            (
                "consequence",
                MetaValue::from(
                    "the agent's workspace is missing submodule content (e.g. Strada.Core), so framework-conformant output cannot be expected",
                ),
            ),
        ]
        .into_iter()
        .collect();
        get_logger_safe().warn("Workspace submodules could not be checked out", Some(meta))?;
    }
    Ok(())
}
