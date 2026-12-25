//! `agents/orchestrator-trajectory-replay.ts`: the trajectory replay context used during
//! context construction.

use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::{
    ExecutionTrace, PhaseOutcome, PhaseOutcomeTelemetry,
};
use sb_contracts::learning::types::{TrajectoryPhaseReplay, TrajectoryReplayContext};
use sb_contracts::memory::manager::IMemoryManager;
use sb_js::json::{Object, Value};
use sb_js::{JsString, sort_by};
use sb_rt::start;

use super::orchestrator_context_builder::{
    TaskExecutionReader, TrajectoryInsights, build_project_world_memory_layer,
};
use super::orchestrator_text_utils::{IdentityLinkResolver, resolve_identity_key};
use crate::error::PromptError;

/// The provider router's records. A method that is `None` is one the router does not have.
pub trait ExecutionRecords {
    fn get_recent_execution_traces(
        &self,
        limit: f64,
        identity_key: &str,
    ) -> Option<Result<Vec<ExecutionTrace>, PromptError>>;

    fn get_recent_phase_outcomes(
        &self,
        limit: f64,
        identity_key: &str,
    ) -> Option<Result<Vec<PhaseOutcome>, PromptError>>;
}

/// `resolveTaskRunId(chatId, explicitTaskRunId)`.
pub type TaskRunIdResolver = Box<dyn Fn(Option<&str>, Option<&str>) -> Option<String>>;

pub struct TrajectoryReplayDeps {
    pub trajectory_replay_retriever: Option<Rc<dyn TrajectoryInsights>>,
    pub task_execution_store: Option<Rc<dyn TaskExecutionReader>>,
    pub user_profile_store: Option<Rc<dyn IdentityLinkResolver>>,
    pub memory_manager: Option<Rc<dyn IMemoryManager>>,
    pub project_path: String,
    pub provider_router: Option<Rc<dyn ExecutionRecords>>,
    pub resolve_task_run_id: TaskRunIdResolver,
}

#[derive(Clone, Debug, Default)]
pub struct TrajectoryReplayParams {
    pub chat_id: String,
    pub user_id: Option<String>,
    pub conversation_id: Option<String>,
    pub channel_type: Option<String>,
    pub since_timestamp: Option<f64>,
    pub task_run_id: Option<String>,
}

fn apply_telemetry(replay: &mut TrajectoryPhaseReplay, telemetry: Option<&PhaseOutcomeTelemetry>) {
    replay.verifier_decision = telemetry
        .and_then(|t| t.verifier_decision)
        .map(|v| v.as_str().to_owned());
    replay.phase_verdict = telemetry
        .and_then(|t| t.phase_verdict)
        .map(|v| v.as_str().to_owned());
    replay.phase_verdict_score = telemetry.and_then(|t| t.phase_verdict_score);
    replay.retry_count = telemetry.and_then(|t| t.retry_count);
    replay.rollback_depth = telemetry.and_then(|t| t.rollback_depth);
}

fn from_trace(trace: &ExecutionTrace) -> TrajectoryPhaseReplay {
    TrajectoryPhaseReplay {
        phase: trace.phase.as_str().to_owned(),
        role: trace.role.as_str().to_owned(),
        provider: trace.provider.clone(),
        model: trace.model.clone(),
        source: trace.source.as_str().to_owned(),
        status: None,
        verifier_decision: None,
        phase_verdict: None,
        phase_verdict_score: None,
        retry_count: None,
        rollback_depth: None,
        timestamp: trace.timestamp,
        read_from: Object::new(),
    }
}

fn from_outcome(outcome: &PhaseOutcome) -> TrajectoryPhaseReplay {
    let mut replay = TrajectoryPhaseReplay {
        phase: outcome.phase.as_str().to_owned(),
        role: outcome.role.as_str().to_owned(),
        provider: outcome.provider.clone(),
        model: outcome.model.clone(),
        source: outcome.source.as_str().to_owned(),
        status: Some(outcome.status.as_str().to_owned()),
        verifier_decision: None,
        phase_verdict: None,
        phase_verdict_score: None,
        retry_count: None,
        rollback_depth: None,
        timestamp: outcome.timestamp,
        read_from: Object::new(),
    };
    apply_telemetry(&mut replay, outcome.telemetry.as_ref());
    replay
}

/// Whether an event belongs to the chat, and to the task run or the time window.
fn correlated(
    params: &TrajectoryReplayParams,
    run: Option<&str>,
    chat_id: Option<&str>,
    task_run_id: Option<&str>,
    timestamp: f64,
) -> bool {
    chat_id == Some(params.chat_id.as_str())
        && match run {
            Some(run) => task_run_id == Some(run),
            None => params
                .since_timestamp
                .is_none_or(|since| timestamp >= since),
        }
}

fn phase_telemetry(
    deps: &TrajectoryReplayDeps,
    params: &TrajectoryReplayParams,
    identity_key: &str,
) -> Result<Vec<TrajectoryPhaseReplay>, PromptError> {
    let Some(router) = &deps.provider_router else {
        return Ok(Vec::new());
    };

    let run = (deps.resolve_task_run_id)(Some(&params.chat_id), params.task_run_id.as_deref())
        .filter(|r| !r.is_empty());
    let run = run.as_deref();
    let mut traces = router
        .get_recent_execution_traces(100.0, identity_key)
        .transpose()?
        .unwrap_or_default();
    traces.retain(|t| {
        correlated(
            params,
            run,
            t.chat_id.as_deref(),
            t.task_run_id.as_deref(),
            t.timestamp,
        )
    });
    let mut outcomes = router
        .get_recent_phase_outcomes(100.0, identity_key)
        .transpose()?
        .unwrap_or_default();
    outcomes.retain(|o| {
        correlated(
            params,
            run,
            o.chat_id.as_deref(),
            o.task_run_id.as_deref(),
            o.timestamp,
        )
    });

    // Keyed by phase, role, provider, model and source, in the order first met.
    let mut keys: Vec<String> = Vec::new();
    let mut replays: Vec<TrajectoryPhaseReplay> = Vec::new();
    let key_of = |r: &TrajectoryPhaseReplay| {
        [
            r.phase.as_str(),
            &r.role,
            &r.provider,
            r.model.as_deref().unwrap_or_default(),
            &r.source,
        ]
        .join(":")
    };

    for trace in &traces {
        let replay = from_trace(trace);
        let key = key_of(&replay);
        match keys.iter().position(|k| *k == key) {
            Some(at) => {
                if let Some(existing) = replays.get_mut(at)
                    && existing.timestamp.partial_cmp(&trace.timestamp)
                        != Some(std::cmp::Ordering::Greater)
                {
                    *existing = replay;
                }
            }
            None => {
                keys.push(key);
                replays.push(replay);
            }
        }
    }

    for outcome in &outcomes {
        let replay = from_outcome(outcome);
        let key = key_of(&replay);
        match keys.iter().position(|k| *k == key) {
            Some(at) => {
                if let Some(existing) = replays.get_mut(at) {
                    if outcome.timestamp >= existing.timestamp {
                        *existing = replay;
                    } else {
                        // An older outcome gives the newer trace its verdict.
                        existing.status = replay.status;
                        apply_telemetry(existing, outcome.telemetry.as_ref());
                    }
                }
            }
            None => {
                keys.push(key);
                replays.push(replay);
            }
        }
    }

    sort_by(&mut replays, |left, right| left.timestamp - right.timestamp);
    let from = replays.len().saturating_sub(12);
    Ok(replays.split_off(from))
}

/// `??` over a stored list: a row's `null` is missing too.
fn stored_insights(value: &Value) -> Option<Vec<JsString>> {
    value.as_array().map(|items| {
        items
            .iter()
            .filter_map(|item| item.as_str().cloned())
            .collect()
    })
}

/// The replay context of a turn.
pub async fn build_trajectory_replay_context(
    deps: Rc<TrajectoryReplayDeps>,
    params: TrajectoryReplayParams,
) -> Result<TrajectoryReplayContext, PromptError> {
    let identity_key = resolve_identity_key(
        &params.chat_id,
        params.user_id.as_deref(),
        params.conversation_id.as_deref(),
        deps.user_profile_store.as_deref(),
        params.channel_type.as_deref(),
    )?;
    let memory = match &deps.task_execution_store {
        Some(store) => store.get_memory(&identity_key)?,
        None => None,
    };
    let exact = match (
        params.task_run_id.as_deref().filter(|r| !r.is_empty()),
        &deps.trajectory_replay_retriever,
    ) {
        (Some(run), Some(retriever)) => {
            Some(retriever.get_replay_context_for_task_run(run, &params.chat_id)?)
        }
        _ => None,
    };
    let has_exact = exact.as_ref().is_some_and(|e| e.found);
    let context = exact.and_then(|e| e.replay_context);
    let section = start(build_project_world_memory_layer(
        deps.memory_manager.clone(),
        deps.project_path.clone(),
    ))
    .await?;
    let telemetry = phase_telemetry(&deps, &params, &identity_key)?;

    // With an exact match, the task's own memory does not stand in for what it lacks.
    let memory = memory.filter(|_| !has_exact);
    let context = context.unwrap_or_default();
    let mut insights = context
        .learned_insights
        .or_else(|| {
            memory
                .as_ref()
                .and_then(|m| stored_insights(&m.learned_insights))
        })
        .unwrap_or_default();
    insights.truncate(4);
    let branch = context.branch_summary.or_else(|| {
        memory
            .as_ref()
            .and_then(|m| m.branch_summary.as_deref().map(JsString::from))
    });
    let verifier = context.verifier_summary.or_else(|| {
        memory
            .as_ref()
            .and_then(|m| m.verifier_summary.as_deref().map(JsString::from))
    });

    Ok(TrajectoryReplayContext {
        project_world_fingerprint: context
            .project_world_fingerprint
            .or_else(|| Some(section.fingerprint.to_string_lossy())),
        project_world_summary: context
            .project_world_summary
            .or_else(|| Some(section.summary.as_str().into())),
        branch_summary: branch,
        verifier_summary: verifier,
        learned_insights: Some(insights),
        phase_telemetry: Some(if telemetry.is_empty() {
            context.phase_telemetry.unwrap_or_default()
        } else {
            telemetry
        }),
        read_from: Object::new(),
    })
}
