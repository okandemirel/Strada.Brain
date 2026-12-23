//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub struct WorkspaceCommitResultCapturesPruned {
    pub removed: f64,
    pub bytes: f64,
    pub kept: f64,
}

#[derive(Clone)]
pub struct WorkspaceCommitResultCommitsReplayed {
    pub replayed: f64,
    pub skipped: f64,
    pub shas: Vec<String>,
    pub submodules: Option<Vec<crate::agents_multi_workspace_commit_result::WorkspaceCommitResultCommitsReplayedSubmodulesItem>>,
}

#[derive(Clone)]
pub struct WorkspaceCommitResultCommitsReplayedSubmodulesItem {
    pub path: String,
    pub replayed: f64,
    pub note: Option<sb_js::json::Value>,
}

#[derive(Clone)]
pub struct WorkspaceCommitResultChangeReview {
    pub id: String,
    pub path: String,
    pub changes: f64,
    pub undoable: f64,
}

#[derive(Clone)]
pub struct WorkspaceCommitResult {
    pub written: Vec<String>,
    pub conflicts: Vec<String>,
    pub refused_system_owned: Option<Vec<String>>,
    pub refused_framework_package: Option<Vec<String>>,
    pub removed: Vec<String>,
    pub deleted: Vec<String>,
    pub failed: Vec<String>,
    pub conflicts_quarantined_under: Option<String>,
    pub quarantined: f64,
    pub captures_pruned:
        Option<crate::agents_multi_workspace_commit_result::WorkspaceCommitResultCapturesPruned>,
    pub commits_replayed:
        Option<crate::agents_multi_workspace_commit_result::WorkspaceCommitResultCommitsReplayed>,
    pub change_review:
        Option<crate::agents_multi_workspace_commit_result::WorkspaceCommitResultChangeReview>,
}
