//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[async_trait::async_trait(?Send)]
pub trait WorkspaceLease {
    fn id(&self) -> String;
    fn kind(&self) -> crate::agents_multi_workspace_lease_manager::WorkspaceLeaseKind;
    fn source_root(&self) -> String;
    fn lease_root(&self) -> String;
    fn path(&self) -> String;
    fn label(&self) -> Option<String>;
    fn worker_id(&self) -> Option<String>;
    fn created_at(&self) -> f64;
    async fn commit(
        &self,
    ) -> Result<crate::agents_multi_workspace_commit_result::WorkspaceCommitResult, crate::AppError>;
    async fn release(&self) -> Result<(), crate::AppError>;
}

#[derive(Clone)]
pub enum WorkspaceLeaseKind {
    GitWorktree,
    TempCopy,
}
