//! `agents/trajectory-replay-retriever.test.ts` "records the route-level owner so it reaches
//! that owner and nobody else": through the task planner and the learning pipeline.
#![allow(clippy::unwrap_used)]

use std::rc::Rc;

use sb_contracts::learning::types::DEFAULT_LEARNING_CONFIG;
use sb_learning::agents::trajectory_replay_retriever::{InsightsParams, TrajectoryReplayRetriever};
use sb_learning::learning::pipeline::learning_pipeline::facade::LearningPipeline;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_replay::TempDir;
use sb_verify::agents::autonomy::task_planner::{
    EndTaskParams, StartTaskParams, TaskPlanner, TaskPlannerOptions,
};

const TASK: &str = "Fix Unity editor crash during level generation";
const PROJECT: &str = "/projects/apiary";

#[test]
fn records_the_route_level_owner_so_it_reaches_that_owner_and_nobody_else() {
    let dir = TempDir::new().unwrap();
    sb_log::create_logger("error", &dir.join("test.log")).unwrap();
    let path = dir.join("learning.db");
    sb_rt::run(async move {
        let db = sb_sqlite::Db::spawn().unwrap();
        let storage = LearningStorage::new(db, path);
        storage.initialize().unwrap();
        let mut config = DEFAULT_LEARNING_CONFIG.clone();
        config.enabled = true;
        let pipeline = LearningPipeline::new(storage.clone(), config, None, None, None).unwrap();

        let mut planner = TaskPlanner::new(TaskPlannerOptions::default());
        planner
            .start_task(StartTaskParams {
                session_id: "session-a".to_owned(),
                chat_id: Some("chat-a".to_owned()),
                user_id: Some("user-a".to_owned()),
                project_id: Some(PROJECT.to_owned()),
                task_description: TASK.into(),
                learning_pipeline: Some(Rc::new(pipeline)),
            })
            .unwrap();
        planner
            .end_task(EndTaskParams {
                success: true,
                had_errors: false,
                error_count: 0.0,
                ..EndTaskParams::default()
            })
            .unwrap();
        storage.flush().unwrap();

        let retriever = TrajectoryReplayRetriever::new(storage, None);
        let matched = |user: &str| {
            retriever
                .get_insights_for_task(&InsightsParams {
                    task_description: TASK.into(),
                    project_world_fingerprint: None,
                    max_insights: None,
                    user_id: Some(user.to_owned()),
                    project_id: Some(PROJECT.to_owned()),
                })
                .unwrap()
                .matched_trajectory_ids
                .len()
        };
        assert_eq!(matched("user-a"), 1);
        assert_eq!(matched("user-b"), 0);
    })
    .unwrap();
}
