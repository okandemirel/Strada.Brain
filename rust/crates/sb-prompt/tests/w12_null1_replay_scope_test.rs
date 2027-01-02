//! `agents/trajectory-replay-retriever.test.ts`, the per-turn context build: with the real
//! retriever behind it, a recorded run reaches its own user's prompt and no other's.
#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
#[path = "../../sb-learning/tests/common/records.rs"]
mod records;

use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::{
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_js::json;
use sb_learning::agents::trajectory_replay_retriever::TrajectoryReplayRetriever;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_prompt::agents::orchestrator_context_builder as cb;
use sb_replay::TempDir;

const PROJECT: &str = "/projects/apiary";
const CHAT: &str = "chat-1";
const TASK: &str = "Fix the Unity editor crash during level generation";

async fn context_for(retriever: Rc<TrajectoryReplayRetriever>, user: &str) -> String {
    let deps = cb::ContextBuilderDeps {
        memory_manager: None,
        rag_pipeline: None,
        task_execution_store: None,
        soul_loader: None,
        dm_policy: None,
        active_goal_trees: Rc::default(),
        project_path: PROJECT.to_owned(),
        default_language: "en".to_owned(),
        system_prompt: "base".into(),
        task_classifier: Box::new(|_| {
            Ok(TaskClassification {
                r#type: TaskType::parse("debugging").unwrap(),
                complexity: TaskComplexity::parse("simple").unwrap(),
                criticality: TaskCriticality::parse("low").unwrap(),
            })
        }),
        tool_metadata_by_name: HashMap::new(),
        tool_definitions: Vec::new(),
        runtime_artifact_manager: None,
        trajectory_replay_retriever: Some(retriever),
        get_task_execution_context: None,
        runtime_artifact_matches: None,
        build_worker_tool_definitions: None,
        skill_entries: None,
    };
    cb::build_context_layers(
        Rc::new(deps),
        CHAT.to_owned(),
        CHAT.to_owned(),
        TASK.into(),
        None,
        None,
        Some(cb::RecallIdentity {
            user_id: Some(user.to_owned()),
            project_id: Some(PROJECT.to_owned()),
        }),
    )
    .await
    .unwrap()
    .context
    .to_string_lossy()
}

#[test]
fn a_recorded_run_reaches_its_own_users_prompt_and_no_other() {
    let dir = TempDir::new().unwrap();
    sb_log::create_logger("error", &dir.join("test.log")).unwrap();
    let (path, home) = (dir.join("learning.db"), dir.join("home"));
    sb_rt::run(async move {
        let db = sb_sqlite::Db::spawn().unwrap();
        let storage = LearningStorage::with_strada_home(db, path, home);
        storage.initialize().unwrap();
        let created = sb_rt::date_now() - 1_000.0;
        let row = format!(
            r#"{{"id":"traj_alice","sessionId":"session-1","chatId":"chat-alice",
            "userId":"alice","projectId":"{PROJECT}","taskDescription":"{TASK}","steps":[],
            "outcome":{{"success":true,"totalSteps":3,"hadErrors":false,"errorCount":0,
            "durationMs":1000,"completionRate":1,"replayContext":{{
            "branchSummary":"the branch alice took","learnedInsights":[]}}}},
            "appliedInstinctIds":[],"createdAt":{created},"processed":false}}"#
        );
        storage
            .create_trajectory(records::trajectory(&json::parse(&row).unwrap()))
            .unwrap();
        storage.flush().unwrap();
        let retriever = Rc::new(TrajectoryReplayRetriever::new(storage, None));

        let for_alice = context_for(retriever.clone(), "alice").await;
        assert!(for_alice.contains("the branch alice took"), "{for_alice}");
        let for_bob = context_for(retriever, "bob").await;
        assert!(!for_bob.contains("the branch alice took"), "{for_bob}");
    })
    .unwrap();
}
