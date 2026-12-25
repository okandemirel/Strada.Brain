//! The lease a manager hands out.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_rt::start;

use super::super::lease_code_index::{INDEX_WAIT_MS, index_published_files};
use super::super::lease_commit_ledger::clear_commit_ledger;
use super::super::lease_seed_sidecar::{SeedMap, lease_seed_path};
use super::super::workspace_commit_result::WorkspaceCommitResult;
use super::commit::decide::{CommitRequest, commit_lease};
use super::commit::write::remove_git_worktree;
use super::manager::Inner;
use super::ownership::lease_claim_path;
use crate::error::{Error, Result};
use crate::fsx;

pub(super) struct LeaseHandle {
    pub inner: Rc<Inner>,
    pub id: String,
    pub kind: WorkspaceLeaseKind,
    pub source_root: String,
    pub path: String,
    pub label: Option<String>,
    pub worker_id: Option<String>,
    pub created_at: f64,
    pub lease_seed: Rc<SeedMap>,
    pub source_seed: Rc<SeedMap>,
    pub seed_head: Option<String>,
    pub released: Cell<bool>,
}

/// An error as a lease's caller sees it.
fn app_error(error: Error) -> AppError {
    match error {
        Error::Command(error) => error,
        Error::Fs(error) => AppError {
            code: Some(error.code.clone()).filter(|code| !code.is_empty()),
            ..AppError::new(error.message)
        },
        Error::Js(error) => AppError {
            name: format!("{:?}", error.kind),
            ..AppError::new(error.message)
        },
        other => AppError::new(other.to_string()),
    }
}

async fn commit(lease: Rc<CommitContext>) -> Result<WorkspaceCommitResult> {
    let inner = lease.inner.clone();
    let result = start(commit_lease(
        inner.clone(),
        CommitRequest {
            source_root: lease.source_root.clone(),
            workspace_path: lease.path.clone(),
            lease_seed: lease.lease_seed.clone(),
            source_seed: lease.source_seed.clone(),
            seed_head: lease.seed_head.clone(),
            // Always the project, never the source: a lease derived from another lease would
            // quarantine its conflicts inside the parent workspace.
            quarantine_root: Some(sb_js::path::join(&[
                &inner.project_root,
                ".strada",
                "lease-conflicts",
                &sb_js::slice16(&lease.id, 0, Some(8)),
            ])),
            quarantine_only: false,
        },
    ))
    .await?;
    start(index_published_files(
        inner.code_index.clone(),
        lease.path.clone(),
        lease.source_root.clone(),
        result.clone(),
        INDEX_WAIT_MS,
    ))
    .await;
    Ok(result)
}

/// What the commit of one lease is made from.
struct CommitContext {
    inner: Rc<Inner>,
    id: String,
    source_root: String,
    path: String,
    lease_seed: Rc<SeedMap>,
    source_seed: Rc<SeedMap>,
    seed_head: Option<String>,
}

/// `releaseImpl`: the worktree is removed through git, a copy is just removed.
async fn release_lease(
    inner: Rc<Inner>,
    kind: WorkspaceLeaseKind,
    workspace_path: String,
) -> Result<()> {
    if kind == WorkspaceLeaseKind::GitWorktree {
        start(remove_git_worktree(inner, workspace_path)).await
    } else {
        inner.remove_directory(&workspace_path)
    }
}

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for LeaseHandle {
    fn id(&self) -> String {
        self.id.clone()
    }

    fn kind(&self) -> WorkspaceLeaseKind {
        self.kind
    }

    fn source_root(&self) -> String {
        self.source_root.clone()
    }

    fn lease_root(&self) -> String {
        self.inner.lease_root.clone()
    }

    fn path(&self) -> String {
        self.path.clone()
    }

    fn label(&self) -> Option<String> {
        self.label.clone()
    }

    fn worker_id(&self) -> Option<String> {
        self.worker_id.clone()
    }

    fn created_at(&self) -> f64 {
        self.created_at
    }

    async fn commit(&self) -> std::result::Result<WorkspaceCommitResult, AppError> {
        let context = Rc::new(CommitContext {
            inner: self.inner.clone(),
            id: self.id.clone(),
            source_root: self.source_root.clone(),
            path: self.path.clone(),
            lease_seed: self.lease_seed.clone(),
            source_seed: self.source_seed.clone(),
            seed_head: self.seed_head.clone(),
        });
        commit(context).await.map_err(app_error)
    }

    async fn release(&self) -> std::result::Result<(), AppError> {
        if self.released.replace(true) {
            return Ok(());
        }
        self.inner.active_leases.borrow_mut().remove(&self.id);
        let released = async {
            start(release_lease(
                self.inner.clone(),
                self.kind,
                self.path.clone(),
            ))
            .await?;
            fsx::remove_file(&lease_claim_path(&self.path))?;
            fsx::remove_file(&lease_seed_path(&self.path))?;
            clear_commit_ledger(&self.path);
            Ok::<_, Error>(())
        };
        released.await.map_err(app_error)
    }
}
