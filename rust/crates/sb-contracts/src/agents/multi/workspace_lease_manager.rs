//! The lease declarations of `agents/multi/workspace-lease-manager.ts`.

use super::workspace_commit_result::WorkspaceCommitResult;
use crate::AppError;
use crate::str_union::str_union;

str_union!(WorkspaceLeaseKind {
    GitWorktree = "git-worktree",
    TempCopy = "temp-copy",
});

#[async_trait::async_trait(?Send)]
pub trait WorkspaceLease {
    fn id(&self) -> String;
    fn kind(&self) -> WorkspaceLeaseKind;
    fn source_root(&self) -> String;
    fn lease_root(&self) -> String;
    fn path(&self) -> String;
    fn label(&self) -> Option<String>;
    fn worker_id(&self) -> Option<String>;
    fn created_at(&self) -> f64;
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError>;
    async fn release(&self) -> Result<(), AppError>;
}
