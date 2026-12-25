//! `identity/crash-recovery.ts`: what the system prompt is told after an unclean shutdown.

use sb_contracts::goals::types::GoalTree;
use sb_js::number::number_to_string;

use super::identity_state::IdentityState;
use crate::host::date_now;

/// Context available after an unclean shutdown (`wasCrash` is true in every one).
#[derive(Clone, Debug, PartialEq)]
pub struct CrashRecoveryContext {
    pub was_crash: bool,
    pub downtime_ms: f64,
    pub last_activity_ts: f64,
    pub boot_count: f64,
    pub interrupted_trees: Vec<GoalTree>,
    /// False when goal-tree detection did not run or threw: the empty list is then not a zero.
    pub interrupted_trees_measured: bool,
}

/// `None` for clean restarts. `interrupted_trees` is `None` when detection did not run or
/// failed.
pub fn build_crash_recovery_context(
    was_crash: bool,
    identity_state: &IdentityState,
    interrupted_trees: Option<Vec<GoalTree>>,
) -> Option<CrashRecoveryContext> {
    if !was_crash {
        return None;
    }
    // The boot itself stamps last activity, so the outage runs from the
    // previous session's last activity when the boot captured it.
    let last_activity_ts = identity_state
        .previous_session_activity_ts
        .unwrap_or(identity_state.last_activity_ts);
    let downtime_ms = date_now() - last_activity_ts;
    let measured = interrupted_trees.is_some();
    Some(CrashRecoveryContext {
        was_crash: true,
        downtime_ms,
        last_activity_ts,
        boot_count: identity_state.boot_count,
        interrupted_trees: interrupted_trees.unwrap_or_default(),
        interrupted_trees_measured: measured,
    })
}

/// A duration in milliseconds as human-readable text.
pub fn format_downtime(ms: f64) -> String {
    if ms < 60000.0 {
        return "less than a minute".to_owned();
    }
    let total_minutes = (ms / 60000.0).floor();
    let part = |n: f64, unit: &str| {
        let plural = if n != 1.0 { "s" } else { "" };
        format!("{} {unit}{plural}", number_to_string(n))
    };
    if ms >= 86_400_000.0 {
        let days = (total_minutes / 1440.0).floor();
        let hours = ((total_minutes % 1440.0) / 60.0).floor();
        return format!("{} {}", part(days, "day"), part(hours, "hour"));
    }
    if ms >= 3_600_000.0 {
        let hours = (total_minutes / 60.0).floor();
        let minutes = total_minutes % 60.0;
        return format!("{} {}", part(hours, "hour"), part(minutes, "minute"));
    }
    part(total_minutes, "minute")
}
