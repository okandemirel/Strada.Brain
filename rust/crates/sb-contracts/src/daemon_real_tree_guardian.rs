//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub enum RealTreeGuardianSnapshotLastVerdict {
    Unknown,
    Green,
    Red,
    Blind,
}

#[derive(Clone)]
pub enum RealTreeGuardianSnapshotLastPlayVerdict {
    Unknown,
    Failed,
    Blind,
    Ok,
}

#[derive(Clone)]
pub struct RealTreeGuardianSnapshot {
    pub project_root: String,
    pub last_verdict: crate::daemon_real_tree_guardian::RealTreeGuardianSnapshotLastVerdict,
    pub last_checked_at: f64,
    pub last_error_count: Option<f64>,
    pub last_detail: String,
    pub fix_task_id: Option<String>,
    pub fix_task_started_at: f64,
    pub fix_attempts: f64,
    pub max_fix_attempts: f64,
    pub best_error_count: Option<f64>,
    pub attempts_without_progress: f64,
    pub escalated: bool,
    pub blind_streak: f64,
    pub next_verify_at: f64,
    pub last_play_verdict:
        crate::daemon_real_tree_guardian::RealTreeGuardianSnapshotLastPlayVerdict,
    pub last_play_detail: String,
    pub last_played_at: f64,
    pub play_fix_attempts: f64,
}
