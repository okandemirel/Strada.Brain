//! `awaits` of `held.ts`: how long the caller of a method waits for it, in ticks.

use std::rc::Rc;

use sb_agent::agents::orchestrator::{EngineShell, Orchestrator, OrchestratorOptions};
use sb_contracts::AppError;
use sb_contracts::agents::agent_state::create_initial_state;
use sb_engine::agent_core::engine::port::PortDeps;
use sb_engine::agent_core::engine::reflection::{
    ProactiveDecomposition, ReactiveDecomposition, ReflectionDeps,
};
use sb_js::json::Value;
use sb_memory::memory::unified::user_profile_store::UserProfileStore;
use sb_prompt::agents::orchestrator_trajectory_replay::TrajectoryReplayParams;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_records::checkpoint_store::TaskCheckpointStore;
use sb_replay::TempDir;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::VisibilityReviewParams;
use sb_verify::agents::autonomy::completion_review::CompletionReviewEvidence;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelineEvidence;

use crate::common::{Cli, Providers, Scripted, obj, response, text};
use crate::turns::ticker;

const CHAT: &str = "awaits-1";

async fn wait<T: Clone + 'static>(work: impl Future<Output = Result<T, AppError>> + 'static) {
    sb_rt::start(work).await.unwrap();
}

pub async fn awaits(input: Value) -> Value {
    let project = TempDir::new().unwrap();
    let provider = Scripted::new("mock", false, || {
        Ok(response(r#"{"decision":"allow"}"#.into()))
    });
    let mut options = OrchestratorOptions::new(
        Rc::new(Providers(provider.clone())),
        Vec::new(),
        Rc::new(Cli(Rc::default())),
        project.path().to_owned(),
        ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
    );
    options.read_only = false;
    options.require_confirmation = false;
    options.env = Some(std::rc::Rc::new(sb_log::runtime_paths::Env::from(
        sb_replay::tool_failure_env(),
    )));
    let db = sb_sqlite::Db::spawn().unwrap();
    let handle = db.open(":memory:").unwrap();
    let profiles = Rc::new(UserProfileStore::new(db.clone(), handle).unwrap());
    options.user_profile_store = Some(profiles.clone());
    let orchestrator = Orchestrator::new(options).unwrap();
    let mut checkpoints =
        TaskCheckpointStore::new(db, format!("{}/checkpoints.db", project.path()));
    checkpoints.initialize().unwrap();
    orchestrator.set_task_checkpoint_store(Rc::new(checkpoints));

    let sessions = orchestrator.session_manager_for_tests();
    let session = sessions.get_or_create_session(CHAT).unwrap();
    let strategy = orchestrator
        .fixed_strategy_for_tests("Add a tower", CHAT, "mock", None, provider)
        .unwrap();
    let shell = EngineShell(orchestrator.clone());
    let ticks = ticker();
    match text(&input, "method").unwrap().as_str() {
        "runProactiveGoalDecomposition" => {
            wait(
                shell.run_proactive_goal_decomposition(ProactiveDecomposition {
                    conversation_scope: CHAT.to_owned(),
                    user_message: "Add a tower".into(),
                    chat_id: CHAT.to_owned(),
                    session,
                    agent_state: create_initial_state("Add a tower".into()),
                    signal: None,
                    on_usage: None,
                }),
            )
            .await
        }
        "runReactiveGoalDecomposition" => {
            wait(
                shell.run_reactive_goal_decomposition(ReactiveDecomposition {
                    conversation_scope: CHAT.to_owned(),
                    chat_id: CHAT.to_owned(),
                    session,
                    response_text: "failed".into(),
                    on_usage: None,
                }),
            )
            .await
        }
        "runVisibilityReview" => {
            let params = VisibilityReviewParams {
                chat_id: CHAT.to_owned(),
                identity_key: CHAT.to_owned(),
                prompt: "Add a tower".into(),
                draft: "Shall I?".into(),
                evidence: evidence(strategy.task.into()),
                task: strategy.task,
                strategy,
                can_inspect_locally: true,
                usage_handler: None,
            };
            let deps = orchestrator.intervention_deps_for_tests();
            wait(deps.run_visibility_review(params)).await
        }
        "buildTrajectoryReplayContext" => {
            wait(
                orchestrator.build_trajectory_replay_context(TrajectoryReplayParams {
                    chat_id: CHAT.to_owned(),
                    ..TrajectoryReplayParams::default()
                }),
            )
            .await
        }
        "clearRunCheckpoint" => {
            wait(shell.clear_run_checkpoint("task-1".to_owned()).unwrap()).await
        }
        _ => {
            use sb_engine::agent_core::engine::setup::SetupDeps;
            wait(shell.maybe_update_user_profile_from_prompt(
                CHAT.to_owned(),
                CHAT.to_owned(),
                text(&input, "prompt").unwrap().as_str().into(),
                Some("u-1".to_owned()),
                Some("cli".to_owned()),
            ))
            .await
        }
    }
    let ticks = ticks();
    let autonomous = profiles.is_autonomous_mode(CHAT).await.unwrap().enabled;
    orchestrator.dispose().await;
    obj(vec![
        ("ticks", ticks),
        ("autonomous", Value::Bool(autonomous)),
    ])
}

fn evidence(
    task: sb_verify::agents::autonomy::verifier_pipeline::ReviewTask,
) -> VerifierPipelineEvidence {
    VerifierPipelineEvidence {
        review: CompletionReviewEvidence {
            touched_files: Vec::new(),
            recent_failures: Vec::new(),
            recent_failures_retried_ok: false,
            recent_failure_answers: None,
            recent_log_issues: Vec::new(),
            recent_steps: Vec::new(),
            total_step_count: 0,
            inspection_step_count: 0,
            verification_step_count: 0,
            mutation_step_count: 0,
            verification_state: SelfVerification::new().get_state(),
        },
        task,
        has_terminal_failure_report: false,
        conformance_required: false,
        consecutive_same_errors: 0,
        repeated_error_signature: None,
        verification_tooling: None,
        unverifiable_decision: None,
    }
}
