//! A usage record that fails ends the planning call as a failed one
//! (`goals/goal-decomposer.ts:631,696`), through both entry points of the shell.

#![allow(clippy::unwrap_used, clippy::large_futures)]

mod ag2_turns_support;

use std::rc::Rc;

use ag2_turns_support::{Chan, Model, logged, options, queued, text_reply};
use sb_agent::agents::orchestrator::{EngineShell, Orchestrator};
use sb_contracts::AppError;
use sb_contracts::agents::agent_state::create_initial_state;
use sb_engine::agent_core::engine::reflection::{
    ProactiveDecomposition, ReactiveDecomposition, ReflectionDeps as _,
};
use sb_goals::goals::decompose::decomposer::DecomposerSettings;
use sb_goals::goals::goal_decomposer::GoalDecomposer;
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::TempDir;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::UsageHandler;

const PLAN: &str = r#"{"nodes":[{"id":"s1","task":"Add the inventory","dependsOn":[],"needsFurtherDecomposition":false},{"id":"s2","task":"Add the save file","dependsOn":["s1"],"needsFurtherDecomposition":false}]}"#;
const ASKED: &str = "First add an inventory system, then add a save system, and after that write tests for both of them and fix what they find.";

/// The summary the proactive call leaves on the plan, with a usage record that answers `record`.
fn planned(record: Result<(), &'static str>) -> Option<String> {
    ag2_turns_support::run(async move {
        let project = TempDir::new().unwrap();
        let planner = Model::new(queued(Vec::new(), Some(text_reply(PLAN))));
        let decomposer = GoalDecomposer::new(
            Some(planner),
            ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default()),
            Rc::new(Env::from([("STRADA_HOME".to_owned(), project.path())])),
            DecomposerSettings {
                max_depth: 3.0,
                outage_backoff_ms: vec![0.0],
                streaming_enabled: Some(false),
            },
        );
        let model = Model::new(queued(Vec::new(), None));
        let channel: Rc<Chan> = Rc::default();
        let mut opts = options(&model, Vec::new(), &channel, &project.path());
        opts.goal_decomposer = Some(decomposer);
        let orchestrator = Orchestrator::new(opts).unwrap();
        let shell = EngineShell(orchestrator.clone());
        let on_usage: UsageHandler =
            Rc::new(move |_| record.map_err(|message| AppError::new(message)));
        let session = orchestrator
            .session_manager_for_tests()
            .get_or_create_session("chat-1")
            .unwrap();
        let state = shell
            .run_proactive_goal_decomposition(ProactiveDecomposition {
                conversation_scope: "chat-1".to_owned(),
                user_message: ASKED.into(),
                chat_id: "chat-1".to_owned(),
                session: session.clone(),
                agent_state: create_initial_state(ASKED.into()),
                signal: None,
                on_usage: Some(on_usage.clone()),
            })
            .await
            .unwrap();
        shell
            .run_reactive_goal_decomposition(ReactiveDecomposition {
                conversation_scope: "chat-1".to_owned(),
                chat_id: "chat-1".to_owned(),
                session,
                response_text: "the build failed".into(),
                on_usage: Some(on_usage),
            })
            .await
            .unwrap();
        state.plan.map(|plan| plan.to_string_lossy())
    })
}

#[test]
fn a_usage_record_that_fails_drops_the_reply() {
    let failed = || {
        logged("Goal decomposition LLM call failed")
            .iter()
            .filter(|meta| {
                meta.get("error")
                    .is_some_and(|e| format!("{e:?}").contains("database is locked"))
            })
            .count()
    };

    let kept = planned(Ok(())).unwrap();
    assert!(kept.contains("2 sub-goals"), "{kept}");
    assert_eq!(failed(), 0);

    let dropped = planned(Err("database is locked")).unwrap();
    assert!(dropped.contains("1 sub-goal"), "{dropped}");
    // The proactive call and the reactive one.
    assert_eq!(failed(), 2);
}
