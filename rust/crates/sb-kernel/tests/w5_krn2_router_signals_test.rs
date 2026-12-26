//! `agent-core/routing/trajectory-phase-signal-retriever.test.ts`. `LearningStorage` is a later
//! unit (W5-LRN1): a list stands in behind `ReplayStorage`, newest first as the storage answers,
//! with each trajectory's latest verdict score. The success and failure counts are left out.
#![allow(clippy::unwrap_used, clippy::float_cmp)]

mod w5_krn2_router_common;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::ExecutionPhase;
use sb_contracts::learning::types::{
    Trajectory, TrajectoryOutcome, TrajectoryPhaseReplay, TrajectoryReplayContext,
};
use sb_js::json::Object;
use sb_kernel::agent_core::routing::trajectory_phase_signal_retriever::{
    PhaseSignals, ReplayStorage, SignalQuery, TrajectoryPhaseSignal, TrajectoryPhaseSignalRetriever,
};
use w5_krn2_router_common::now_ms;

#[derive(Default)]
struct Stored {
    trajectories: Vec<Trajectory>,
    verdicts: Vec<(String, f64)>,
}

impl ReplayStorage for Stored {
    fn get_trajectories(&self, limit: f64) -> Result<Vec<Trajectory>, AppError> {
        let mut all = self.trajectories.clone();
        all.sort_by(|a, b| b.created_at.total_cmp(&a.created_at));
        all.truncate(limit as usize);
        Ok(all)
    }

    fn get_latest_trajectory_verdict_scores(
        &self,
        ids: &[String],
    ) -> Result<Vec<(String, f64)>, AppError> {
        Ok(self
            .verdicts
            .iter()
            .filter(|(id, _)| ids.contains(id))
            .cloned()
            .collect())
    }
}

struct Phase {
    phase: &'static str,
    role: &'static str,
    provider: &'static str,
    status: &'static str,
    decision: &'static str,
    retries: Option<f64>,
    rollbacks: Option<f64>,
    at: f64,
}

fn approved(phase: &'static str, provider: &'static str, at: f64) -> Phase {
    Phase {
        phase,
        role: "planner",
        provider,
        status: "approved",
        decision: "approve",
        retries: None,
        rollbacks: None,
        at,
    }
}

const WORLD: &str = "root tiki arrows modules castle systems 9";
const TASK: &str = "Fix the Unity editor crash while generating 100 levels";

fn trajectory(
    id: &str,
    task: &str,
    success: bool,
    phases: Vec<Phase>,
    created_at: f64,
) -> Trajectory {
    let telemetry = phases
        .into_iter()
        .map(|p| TrajectoryPhaseReplay {
            phase: p.phase.to_owned(),
            role: p.role.to_owned(),
            provider: p.provider.to_owned(),
            model: Some(format!("{}-model", p.provider)),
            source: "supervisor-strategy".to_owned(),
            status: Some(p.status.to_owned()),
            verifier_decision: Some(p.decision.to_owned()),
            phase_verdict: None,
            phase_verdict_score: None,
            retry_count: p.retries,
            rollback_depth: p.rollbacks,
            timestamp: p.at,
            read_from: Object::new(),
        })
        .collect();
    Trajectory {
        id: id.to_owned(),
        session_id: "session-1".to_owned(),
        chat_id: None,
        task_run_id: None,
        user_id: None,
        project_id: None,
        task_description: task.into(),
        steps: Vec::new(),
        outcome: TrajectoryOutcome {
            success,
            final_output: None,
            total_steps: 3.0,
            had_errors: !success,
            error_count: if success { 0.0 } else { 2.0 },
            duration_ms: 1000.0,
            completion_rate: 0.8,
            replay_context: Some(TrajectoryReplayContext {
                project_world_fingerprint: Some(WORLD.to_owned()),
                project_world_summary: Some("root=/projects/arrows | modules=Castle".into()),
                branch_summary: Some("stable checkpoint: inspected Level_031".into()),
                verifier_summary: Some(
                    if success {
                        "playmode repro clean"
                    } else {
                        "live repro still crashes"
                    }
                    .into(),
                ),
                learned_insights: Some(vec!["Avoid repeating YAML-only assumptions.".into()]),
                phase_telemetry: Some(telemetry),
                read_from: Object::new(),
            }),
            read_from: Object::new(),
        },
        applied_instinct_ids: Vec::new(),
        created_at,
        processed: false,
        processing_metadata: None,
    }
}

fn signals(stored: Stored, phase: ExecutionPhase) -> Vec<TrajectoryPhaseSignal> {
    TrajectoryPhaseSignalRetriever::new(Rc::new(stored), None)
        .get_signals_for_task(&SignalQuery {
            task_description: "Fix the Unity crash during 100-level generation",
            phase,
            project_world_fingerprint: Some(WORLD),
        })
        .unwrap()
}

fn of<'a>(signals: &'a [TrajectoryPhaseSignal], provider: &str) -> &'a TrajectoryPhaseSignal {
    signals.iter().find(|s| s.provider == provider).unwrap()
}

#[test]
fn aggregates_phase_provider_replay_signals_from_similar_trajectories() {
    let now = now_ms();
    let failure = Phase {
        status: "replanned",
        decision: "replan",
        retries: Some(4.0),
        rollbacks: Some(2.0),
        ..approved("planning", "alpha", now - 2_000.0)
    };
    let stored = Stored {
        trajectories: vec![
            trajectory(
                "traj_beta_success",
                TASK,
                true,
                vec![approved("planning", "beta", now - 4_000.0)],
                now - 4_000.0,
            ),
            trajectory(
                "traj_alpha_failure",
                "Analyze why Unity editor crashes while creating 100 levels",
                false,
                vec![failure],
                now - 2_000.0,
            ),
        ],
        verdicts: Vec::new(),
    };
    let found = signals(stored, ExecutionPhase::Planning);
    let (beta, alpha) = (of(&found, "beta"), of(&found, "alpha"));
    assert!(beta.score > alpha.score);
    assert!(beta.same_world_matches > 0.0);
    // Where the original counts alpha's failures: its one sample scores below neutral.
    assert_eq!(alpha.sample_size, 1.0);
    assert!(alpha.score < 0.5);
}

#[test]
fn does_not_penalize_an_approved_phase_because_a_later_phase_failed() {
    let now = now_ms();
    let later = Phase {
        role: "executor",
        status: "failed",
        decision: "replan",
        ..approved("executing", "alpha", now - 2_000.0)
    };
    let stored = Stored {
        trajectories: vec![trajectory(
            "traj_beta_phase_clean",
            "Plan the fix for the Unity editor crash while generating 100 levels",
            false,
            vec![approved("planning", "beta", now - 3_000.0), later],
            now - 3_000.0,
        )],
        verdicts: Vec::new(),
    };
    let found = signals(stored, ExecutionPhase::Planning);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].provider, "beta");
    assert_eq!(found[0].sample_size, 1.0);
    assert_eq!(found[0].verdict_sample_size, 0.0);
    assert!(found[0].score > 0.6);
}

fn pair(phase: &'static str, ids: [&str; 2], alpha_at: f64, beta_at: f64) -> Vec<Trajectory> {
    vec![
        trajectory(
            ids[0],
            TASK,
            true,
            vec![approved(phase, "alpha", alpha_at)],
            alpha_at,
        ),
        trajectory(
            ids[1],
            TASK,
            true,
            vec![approved(phase, "beta", beta_at)],
            beta_at,
        ),
    ]
}

#[test]
fn down_weights_synthesis_replay_signals_when_the_latest_verdict_for_a_trajectory_is_poor() {
    let now = now_ms();
    let stored = Stored {
        trajectories: pair(
            "synthesis",
            ["traj_alpha_clean", "traj_beta_clean"],
            now - 4_000.0,
            now - 2_000.0,
        ),
        verdicts: vec![
            ("traj_alpha_clean".to_owned(), 0.2),
            ("traj_beta_clean".to_owned(), 0.95),
        ],
    };
    let found = signals(stored, ExecutionPhase::Synthesis);
    let (alpha, beta) = (of(&found, "alpha"), of(&found, "beta"));
    assert!(alpha.verdict_score < beta.verdict_score);
    assert!(alpha.score < beta.score);
}

#[test]
fn does_not_apply_trajectory_verdict_weighting_to_planning_replay_signals() {
    let now = now_ms();
    let stored = Stored {
        trajectories: pair(
            "planning",
            ["traj_alpha_planning", "traj_beta_planning"],
            now - 2_000.0,
            now - 2_000.0,
        ),
        verdicts: vec![
            ("traj_alpha_planning".to_owned(), 0.1),
            ("traj_beta_planning".to_owned(), 0.95),
        ],
    };
    let found = signals(stored, ExecutionPhase::Planning);
    for provider in ["alpha", "beta"] {
        assert_eq!(of(&found, provider).verdict_sample_size, 0.0);
        assert_eq!(of(&found, provider).verdict_score, 0.5);
    }
}
