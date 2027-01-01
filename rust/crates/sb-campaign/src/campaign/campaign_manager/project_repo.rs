//! How the project's repository and roots are named.

use sb_acceptance::campaign::model::CampaignMilestone;
use sb_js::{JsError, number::number_to_string};

use crate::re::{Rx, js_regex};
use crate::units::{lossy, units};

js_regex!(BACKSLASHES, r"\\", "g");
js_regex!(DOT_SLASH, r"^\.\/", "");
js_regex!(TRAILING_SLASHES, r"\/+$", "");

/// `git status` over the BUILD INPUTS only.
pub const DIRTY_STATUS_ARGS: [&str; 7] = [
    "status",
    "--porcelain",
    "--ignore-submodules=none",
    "--",
    ".",
    ":(exclude).strada",
    ":(exclude)Recordings",
];

/// A project-relative path, compared without separator or "./" noise.
pub fn normalize_rel(path: &str) -> Result<String, JsError> {
    let slashed = BACKSLASHES.sub(&units(path), "/")?;
    let bare = DOT_SLASH.sub(&slashed, "")?;
    Ok(lossy(&TRAILING_SLASHES.sub(&bare, "")?))
}

/// The id THIS ATTEMPT issues for the runs it asks for.
pub fn attempt_run_id(milestone: &CampaignMilestone) -> String {
    let started = milestone
        .evidence
        .attempt_started_at_ms
        .or(milestone.evidence.started_at_ms)
        .unwrap_or(0.0);
    format!(
        "{}-{}-{}",
        milestone.spec.id,
        number_to_string(milestone.budgets.attempts),
        number_to_string(started)
    )
}

/// Do two project roots name the same directory? Resolved and, where the directory exists,
/// through its real path; case-insensitive on Windows.
pub(crate) fn same_project_root(a: &str, b: &str) -> bool {
    let norm = |p: &str| {
        let cwd = || {
            std::env::current_dir()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let mut out = sb_js::path::resolve(&[p], cwd);
        // A root that no longer exists compares by its resolved spelling.
        if let Ok(real) = sb_log::node_fs::canonicalize(&out) {
            out = real.to_string_lossy().into_owned();
        }
        if cfg!(windows) {
            sb_js::to_lower_case(&out)
        } else {
            out
        }
    };
    a == b || norm(a) == norm(b)
}
