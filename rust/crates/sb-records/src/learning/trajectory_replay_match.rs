//! `learning/trajectory-replay-match.ts`: how well a recorded trajectory matches a task.

use std::collections::HashSet;

use sb_contracts::learning::types::TrajectoryOutcome;
use sb_js::JsString;

use crate::host::date_now;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrajectoryReplayMatch {
    pub task_similarity: f64,
    pub same_world: bool,
    pub recency_score: f64,
    pub verifier_boost: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TrajectoryReplayMatchOptions {
    pub minimum_task_similarity: Option<f64>,
    pub recency_window_days: Option<f64>,
}

pub fn normalize_trajectory_replay_text(value: &str) -> String {
    let lower = sb_js::to_lower_case(value);
    // Neither pattern can run out of backtracking stack.
    let replaced = re!(r"[^a-z0-9\s]+", "gi")
        .replace(&lower, " ")
        .unwrap_or_default();
    let spaced = re!(r"\s+", "g").replace(&replaced, " ").unwrap_or_default();
    sb_js::trim(&spaced).to_owned()
}

pub fn token_similarity(left: &str, right: &str) -> f64 {
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    let left: HashSet<&str> = left.split(' ').collect();
    let right: HashSet<&str> = right.split(' ').collect();
    let intersection = left.intersection(&right).count();
    let denominator = left.len().max(right.len()).max(1);
    intersection as f64 / denominator as f64
}

/// `Math.max(0, value)`, which keeps `NaN`.
fn at_least_zero(value: f64) -> f64 {
    if value.is_nan() {
        value
    } else {
        value.max(0.0)
    }
}

/// The three arguments are the fields of the trajectory the original reads.
pub fn build_trajectory_replay_match(
    task_description: &JsString,
    outcome: &TrajectoryOutcome,
    created_at: f64,
    normalized_task: &str,
    current_world_fingerprint: Option<&str>,
    options: TrajectoryReplayMatchOptions,
) -> Option<TrajectoryReplayMatch> {
    let normalized = normalize_trajectory_replay_text(&task_description.to_string_lossy());
    let task_similarity = token_similarity(normalized_task, &normalized);
    let context = outcome.replay_context.as_ref();
    let trajectory_world = context
        .and_then(|c| c.project_world_fingerprint.as_deref())
        .map(sb_js::trim);
    let same_world = match (current_world_fingerprint, trajectory_world) {
        (Some(current), Some(recorded)) => {
            !current.is_empty() && !recorded.is_empty() && sb_js::trim(current) == recorded
        }
        _ => false,
    };

    let minimum = options.minimum_task_similarity.unwrap_or(0.18);
    if task_similarity < minimum && !same_world {
        return None;
    }

    let window = options.recency_window_days.unwrap_or(30.0);
    let age_days = at_least_zero((date_now() - created_at) / 86_400_000.0);
    let recency_score = at_least_zero(1.0 - age_days / window);
    let verified = context
        .and_then(|c| c.verifier_summary.as_ref())
        .is_some_and(|summary| !summary.is_empty());

    Some(TrajectoryReplayMatch {
        task_similarity,
        same_world,
        recency_score,
        verifier_boost: if verified { 0.05 } else { 0.0 },
    })
}
