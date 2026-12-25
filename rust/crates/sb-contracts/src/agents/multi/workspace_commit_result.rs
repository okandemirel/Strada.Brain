//! `agents/multi/workspace-commit-result.ts`.

#[derive(Clone, Debug, PartialEq)]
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
    pub captures_pruned: Option<CapturesPruned>,
    pub commits_replayed: Option<CommitsReplayed>,
    pub change_review: Option<ChangeReview>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapturesPruned {
    pub removed: f64,
    pub bytes: f64,
    pub kept: f64,
    /// Carried by the original's object though its declared type does not name it.
    pub unmarked: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommitsReplayed {
    pub replayed: f64,
    pub skipped: f64,
    pub shas: Vec<String>,
    pub submodules: Option<Vec<SubmoduleReplay>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubmoduleReplay {
    pub path: String,
    pub replayed: f64,
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChangeReview {
    pub id: String,
    pub path: String,
    pub changes: f64,
    pub undoable: f64,
}
