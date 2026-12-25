//! `RealTreeGuardianSnapshot` of `daemon/real-tree-guardian.ts`.

use sb_js::JsString;

use crate::str_union::str_union;

str_union!(TreeVerdict {
    Unknown = "unknown",
    Green = "green",
    Red = "red",
    Blind = "blind",
});
str_union!(PlayVerdict {
    Unknown = "unknown",
    Ok = "ok",
    Failed = "failed",
    Blind = "blind",
});

#[derive(Clone, Debug, PartialEq)]
pub struct RealTreeGuardianSnapshot {
    pub project_root: String,
    pub last_verdict: TreeVerdict,
    pub last_checked_at: f64,
    pub last_error_count: Option<f64>,
    pub last_detail: JsString,
    pub fix_task_id: Option<String>,
    pub fix_task_started_at: f64,
    pub fix_attempts: f64,
    pub max_fix_attempts: f64,
    pub best_error_count: Option<f64>,
    pub attempts_without_progress: f64,
    pub escalated: bool,
    pub blind_streak: f64,
    pub next_verify_at: f64,
    pub last_play_verdict: PlayVerdict,
    pub last_play_detail: JsString,
    pub last_played_at: f64,
    pub play_fix_attempts: f64,
}
