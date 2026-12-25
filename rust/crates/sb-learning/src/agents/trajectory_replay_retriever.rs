//! `agents/trajectory-replay-retriever.ts`: prior runs like this task, as lines for the prompt.

use sb_contracts::learning::types::{TrajectoryReplayCandidate, TrajectoryReplayContext};
use sb_js::JsString;
use sb_js::number::number_to_string;
use sb_records::learning::trajectory_replay_match::{
    TrajectoryReplayMatchOptions, build_trajectory_replay_match, normalize_trajectory_replay_text,
};

use crate::learning::storage::learning_storage::{
    LearningStorage, LearningStorageError, ReplayQuery,
};
use crate::text::trimmed;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrajectoryReplayInsightResult {
    pub insights: Vec<JsString>,
    pub matched_trajectory_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaskRunReplayContextResult {
    pub found: bool,
    pub replay_context: Option<TrajectoryReplayContext>,
}

#[derive(Clone, Debug, Default)]
pub struct InsightsParams {
    pub task_description: JsString,
    pub project_world_fingerprint: Option<String>,
    /// Default 2.
    pub max_insights: Option<f64>,
    /// Whose turn this is: with no user there is no owner to match and nothing returns.
    pub user_id: Option<String>,
    pub project_id: Option<String>,
}

struct Candidate {
    trajectory: TrajectoryReplayCandidate,
    score: f64,
    same_world: bool,
}

/// `TrajectoryReplayRetriever`.
pub struct TrajectoryReplayRetriever {
    storage: LearningStorage,
    max_trajectories: f64,
}

impl TrajectoryReplayRetriever {
    pub fn new(storage: LearningStorage, max_trajectories: Option<f64>) -> Self {
        TrajectoryReplayRetriever {
            storage,
            max_trajectories: max_trajectories.unwrap_or(120.0),
        }
    }

    pub fn get_insights_for_task(
        &self,
        params: &InsightsParams,
    ) -> Result<TrajectoryReplayInsightResult, LearningStorageError> {
        let task = normalize_trajectory_replay_text(&params.task_description.to_string_lossy());
        let user_id = params.user_id.as_deref().filter(|u| !u.is_empty());
        let (false, Some(user_id)) = (task.is_empty(), user_id) else {
            return Ok(TrajectoryReplayInsightResult::default());
        };

        let mut candidates: Vec<Candidate> = self
            .storage
            .get_replay_trajectories_for_owner(&ReplayQuery {
                user_id: user_id.to_owned(),
                project_id: params.project_id.clone(),
                limit: self.max_trajectories,
            })?
            .into_iter()
            .filter_map(|trajectory| {
                score(
                    trajectory,
                    &task,
                    params.project_world_fingerprint.as_deref(),
                )
            })
            .collect();
        sb_js::sort_by(&mut candidates, |a, b| b.score - a.score);

        let mut result = TrajectoryReplayInsightResult::default();
        if candidates.is_empty() {
            return Ok(result);
        }
        let max = params.max_insights.unwrap_or(2.0);
        let add = |result: &mut TrajectoryReplayInsightResult, line, candidate: &Candidate| {
            result.insights.push(line);
            result
                .matched_trajectory_ids
                .push(candidate.trajectory.id.as_str().to_owned());
        };

        if let Some(best) = candidates.iter().find(|c| c.trajectory.outcome.success) {
            add(&mut result, success_insight(best), best);
        }
        if let Some(best) = candidates.iter().find(|c| !c.trajectory.outcome.success)
            && (result.insights.len() as f64) < max
        {
            add(&mut result, failure_insight(best), best);
        }
        for candidate in &candidates {
            if result.insights.len() as f64 >= max {
                break;
            }
            let id = candidate.trajectory.id.as_str();
            if result.matched_trajectory_ids.iter().any(|held| held == id) {
                continue;
            }
            add(&mut result, success_insight(candidate), candidate);
        }
        Ok(result)
    }

    pub fn get_replay_context_for_task_run(
        &self,
        task_run_id: &str,
        chat_id: Option<&str>,
    ) -> Result<TaskRunReplayContextResult, LearningStorageError> {
        let trajectory = self
            .storage
            .get_trajectory_by_task_run(task_run_id, chat_id)?;
        Ok(TaskRunReplayContextResult {
            found: trajectory.is_some(),
            replay_context: trajectory.and_then(|t| t.outcome.replay_context),
        })
    }
}

fn score(
    trajectory: TrajectoryReplayCandidate,
    task: &str,
    world: Option<&str>,
) -> Option<Candidate> {
    let found = build_trajectory_replay_match(
        &trajectory.task_description,
        &trajectory.outcome,
        trajectory.created_at,
        task,
        world,
        TrajectoryReplayMatchOptions {
            minimum_task_similarity: None,
            recency_window_days: Some(30.0),
        },
    )?;
    let outcome = if !trajectory.outcome.success {
        -0.1
    } else if trajectory.outcome.had_errors {
        0.2
    } else {
        0.35
    };
    let score = found.task_similarity * 0.55
        + if found.same_world { 0.25 } else { 0.0 }
        + found.recency_score * 0.1
        + outcome
        + found.verifier_boost;
    Some(Candidate {
        trajectory,
        score,
        same_world: found.same_world,
    })
}

fn summarize(value: &JsString, max: usize) -> JsString {
    let value = trimmed(value);
    if value.len() <= max {
        return value;
    }
    let head = value.slice(0, Some(max.saturating_sub(1) as i64));
    let mut end = head.len();
    while end > 0
        && head
            .units()
            .get(end - 1)
            .copied()
            .is_some_and(crate::text::is_space)
    {
        end -= 1;
    }
    let mut out = head.slice(0, Some(end as i64));
    out.push_str("…");
    out
}

/// A field of the replay context that says something.
fn said<'a>(
    candidate: &'a Candidate,
    field: impl Fn(&'a TrajectoryReplayContext) -> Option<&'a JsString>,
) -> Option<&'a JsString> {
    candidate
        .trajectory
        .outcome
        .replay_context
        .as_ref()
        .and_then(field)
        .filter(|s| !s.is_empty())
}

/// The scope label, the branch, and the verifier's summary or `otherwise`.
fn parts(candidate: &Candidate, otherwise: String) -> (&'static str, JsString, JsString) {
    let scope = if candidate.same_world {
        "same project/world context"
    } else {
        "similar past task"
    };
    let branch = match said(candidate, |c| c.branch_summary.as_ref()) {
        Some(branch) => summarize(branch, 120),
        None => summarize(&candidate.trajectory.task_description, 96),
    };
    let verifier = match said(candidate, |c| c.verifier_summary.as_ref()) {
        Some(verifier) => summarize(verifier, 120),
        None => otherwise.into(),
    };
    (scope, branch, verifier)
}

fn line(pieces: &[&JsString]) -> JsString {
    let mut out = JsString::new();
    for piece in pieces {
        out.push(piece);
    }
    out
}

fn success_insight(candidate: &Candidate) -> JsString {
    let outcome = &candidate.trajectory.outcome;
    let otherwise = if outcome.had_errors {
        format!(
            "{} errors were resolved before completion",
            number_to_string(outcome.error_count)
        )
    } else {
        "clean verifier outcome".to_owned()
    };
    let (scope, branch, verifier) = parts(candidate, otherwise);
    let learned = said(candidate, |c| {
        c.learned_insights.as_ref().and_then(|l| l.first())
    });
    let insight = match learned {
        Some(learned) => line(&[&" Insight: ".into(), &summarize(learned, 110), &".".into()]),
        None => JsString::new(),
    };
    line(&[
        &format!("Replay success ({scope}): ").into(),
        &branch,
        &format!(". {} steps, ", number_to_string(outcome.total_steps)).into(),
        &verifier,
        &".".into(),
        &insight,
    ])
}

fn failure_insight(candidate: &Candidate) -> JsString {
    let otherwise = format!(
        "{} errors before failure",
        number_to_string(candidate.trajectory.outcome.error_count)
    );
    let (scope, branch, verifier) = parts(candidate, otherwise);
    line(&[
        &format!("Replay warning ({scope}): avoid repeating ").into(),
        &branch,
        &". Last verifier memory: ".into(),
        &verifier,
        &".".into(),
    ])
}
