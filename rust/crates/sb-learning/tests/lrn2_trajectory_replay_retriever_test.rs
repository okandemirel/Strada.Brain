//! `agents/trajectory-replay-retriever.test.ts`.

#![allow(clippy::unwrap_used)]

#[allow(dead_code)]
mod lrn2_b;

use lrn2_b::{NOW, Store, records};
use sb_js::{JsString, json};
use sb_learning::agents::trajectory_replay_retriever::*;
use sb_learning::learning::storage::learning_storage::{LearningStorage, ReplayQuery};
use sb_sqlite::Db;

const USER: &str = "user-a";
const PROJECT: &str = "/projects/apiary";
const WORLD: &str = "root meadow apiary modules swarm systems 9";
const TASK: &str = "Fix the Unity editor crash during level generation";

#[derive(Clone, Copy)]
struct Row<'a> {
    id: &'a str,
    chat: &'a str,
    run: &'a str,
    task: &'a str,
    success: bool,
    branch: &'a str,
    verifier: &'a str,
    insights: &'a [&'a str],
    world: &'a str,
    age: f64,
    user: Option<&'a str>,
    project: Option<&'a str>,
}

const ROW: Row<'static> = Row {
    id: "",
    chat: "",
    run: "",
    task: TASK,
    success: true,
    branch: "",
    verifier: "",
    insights: &[],
    world: WORLD,
    age: 1_000.0,
    user: Some(USER),
    project: Some(PROJECT),
};

fn quoted(s: &str) -> String {
    json::stringify(&json::Value::from(s)).unwrap()
}

fn trajectory_json(row: &Row<'_>) -> String {
    let created = NOW - row.age;
    let result = if row.success {
        r#"{"kind":"success","output":"ok"}"#
    } else {
        r#"{"kind":"error","error":{"category":"runtime","message":"Unity crash"}}"#
    };
    let owner: String = [("userId", row.user), ("projectId", row.project)]
        .iter()
        .filter_map(|(k, v)| v.map(|v| format!(r#""{k}":{},"#, quoted(v))))
        .collect();
    let insights: Vec<String> = row.insights.iter().map(|i| quoted(i)).collect();
    format!(
        r#"{{"id":{},"sessionId":"session-1","chatId":{},"taskRunId":{},{owner}
        "taskDescription":{},
        "steps":[{{"stepNumber":1,"toolName":"file_read","input":{{}},"result":{result},
        "timestamp":{created},"durationMs":0}}],
        "outcome":{{"success":{},"totalSteps":3,"hadErrors":{},"errorCount":{},"durationMs":1000,
        "completionRate":0.8,"replayContext":{{"projectWorldFingerprint":{},
        "projectWorldSummary":"root=/projects/apiary | modules=Swarm","branchSummary":{},
        "verifierSummary":{},"learnedInsights":[{}]}}}},
        "appliedInstinctIds":[],"createdAt":{created},"processed":false}}"#,
        quoted(row.id),
        quoted(row.chat),
        quoted(row.run),
        quoted(row.task),
        row.success,
        !row.success,
        if row.success { 0 } else { 2 },
        quoted(row.world),
        quoted(row.branch),
        quoted(row.verifier),
        insights.join(","),
    )
}

fn create(storage: &LearningStorage, row: &Row<'_>) {
    let value = json::parse(&trajectory_json(row)).unwrap();
    storage
        .create_trajectory(records::trajectory(&value))
        .unwrap();
    storage.flush().unwrap();
}

/// A successful run whose texts name its id.
fn record(storage: &LearningStorage, id: &str, user: &str, project: &str) {
    create(
        storage,
        &Row {
            id,
            chat: &format!("chat-{id}"),
            run: &format!("taskrun-{id}"),
            task: &format!("Fix Unity editor crash in level generation ({id})"),
            branch: &format!("branch of {id}"),
            verifier: &format!("verifier of {id}"),
            insights: &[&format!("insight of {id}")],
            user: Some(user),
            project: Some(project),
            ..ROW
        },
    );
}

fn insights_for(
    storage: &LearningStorage,
    user: Option<&str>,
    project: Option<&str>,
    max_trajectories: Option<f64>,
) -> TrajectoryReplayInsightResult {
    TrajectoryReplayRetriever::new(storage.clone(), max_trajectories)
        .get_insights_for_task(&InsightsParams {
            task_description: TASK.into(),
            max_insights: Some(5.0),
            user_id: user.map(str::to_owned),
            project_id: project.map(str::to_owned),
            ..Default::default()
        })
        .unwrap()
}

fn for_owner(storage: &LearningStorage) -> TrajectoryReplayInsightResult {
    insights_for(storage, Some(USER), Some(PROJECT), None)
}

fn joined(result: &TrajectoryReplayInsightResult) -> String {
    result
        .insights
        .iter()
        .map(JsString::to_string_lossy)
        .collect::<Vec<_>>()
        .join("\n")
}

fn with_store(case: impl FnOnce(&Store) + 'static) {
    sb_rt::run(async move {
        let store = Store::open();
        case(&store);
        store.storage.close().unwrap();
    })
    .unwrap();
}

#[test]
fn surfaces_success_and_failure_replay_insights_for_the_same_world_context() {
    with_store(|store| {
        create(
            &store.storage,
            &Row {
                id: "traj_success",
                chat: "chat-levels",
                run: "taskrun-level-007",
                task: "Fix Unity level generation crash in Level_007",
                branch: "inspected Level_007 asset serialization and runtime import path",
                verifier: "playmode repro is now clean",
                insights: &["Verify runtime import behavior, not just serialized YAML."],
                age: 3_000.0,
                ..ROW
            },
        );
        create(
            &store.storage,
            &Row {
                id: "traj_failure",
                chat: "chat-levels",
                run: "taskrun-level-100",
                task: "Analyze why Unity editor crashes while creating 100 levels",
                success: false,
                branch: "assuming asset YAML alone proved runtime correctness",
                verifier: "live Unity repro still crashes during batch generation",
                insights: &["Do not trust asset text alone for runtime crash analysis."],
                age: 2_000.0,
                ..ROW
            },
        );
        create(
            &store.storage,
            &Row {
                id: "traj_other_world",
                chat: "chat-dashboard",
                run: "taskrun-dashboard",
                task: "Fix web socket reconnect loop in dashboard",
                branch: "dashboard socket retry path",
                verifier: "web smoke passed",
                insights: &["Back off reconnect timing before opening a new socket."],
                world: "root strada brain modules dashboard systems 3",
                ..ROW
            },
        );
        let result = TrajectoryReplayRetriever::new(store.storage.clone(), None)
            .get_insights_for_task(&InsightsParams {
                task_description: TASK.into(),
                project_world_fingerprint: Some(WORLD.to_owned()),
                max_insights: Some(2.0),
                user_id: Some(USER.to_owned()),
                project_id: Some(PROJECT.to_owned()),
            })
            .unwrap();
        let ids = &result.matched_trajectory_ids;
        assert!(ids.contains(&"traj_success".to_owned()));
        assert!(ids.contains(&"traj_failure".to_owned()));
        let first = result.insights[0].to_string_lossy();
        assert!(first.contains("Replay success"));
        assert!(first.contains("same project/world context"));
        assert!(joined(&result).contains("Replay warning"));
        assert!(!joined(&result).contains("dashboard socket retry path"));
    });
}

#[test]
fn retrieves_exact_replay_context_with_chat_scoped_task_run_id_isolation() {
    with_store(|store| {
        let base = Row {
            run: "taskrun-shared",
            user: None,
            project: None,
            ..ROW
        };
        create(
            &store.storage,
            &Row {
                id: "traj_current_chat",
                chat: "chat-replay",
                task: "Fix Level_007 runtime import path",
                branch: "current chat Level_007 branch",
                verifier: "current chat verifier memory",
                insights: &["Current chat replay should win."],
                age: 2_000.0,
                ..base
            },
        );
        create(
            &store.storage,
            &Row {
                id: "traj_other_chat",
                chat: "chat-other",
                task: "Different chat should not leak",
                branch: "foreign branch",
                verifier: "foreign verifier",
                insights: &["Foreign chat replay should stay isolated."],
                ..base
            },
        );
        let retriever = TrajectoryReplayRetriever::new(store.storage.clone(), None);
        let context = |chat| {
            retriever
                .get_replay_context_for_task_run("taskrun-shared", chat)
                .unwrap()
        };
        let scoped = context(Some("chat-replay"));
        assert!(scoped.found);
        let replay = scoped.replay_context.unwrap();
        let branch = replay.branch_summary.unwrap().to_string_lossy();
        assert!(branch.contains("Level_007"));
        let verifier = replay.verifier_summary.unwrap().to_string_lossy();
        assert!(verifier.contains("current chat"));
        let unscoped = context(None).replay_context.unwrap();
        let branch = unscoped.branch_summary.unwrap().to_string_lossy();
        assert!(branch.contains("foreign branch"));
    });
}

#[test]
fn does_not_return_a_trajectory_recorded_for_user_a_to_user_b() {
    with_store(|store| {
        record(&store.storage, "traj_alice", USER, PROJECT);
        let for_b = insights_for(&store.storage, Some("user-b"), Some(PROJECT), None);
        assert!(for_b.matched_trajectory_ids.is_empty());
        assert!(!joined(&for_b).contains("traj_alice"));
        let for_a = for_owner(&store.storage);
        assert_eq!(for_a.matched_trajectory_ids, ["traj_alice"]);
        assert!(
            for_a.insights[0]
                .to_string_lossy()
                .contains("branch of traj_alice")
        );
    });
}

#[test]
fn keeps_the_same_users_trajectories_to_the_project_they_were_recorded_in() {
    with_store(|store| {
        record(&store.storage, "traj_arrows", USER, PROJECT);
        record(
            &store.storage,
            "traj_other_project",
            USER,
            "/projects/other",
        );
        assert_eq!(
            for_owner(&store.storage).matched_trajectory_ids,
            ["traj_arrows"]
        );
    });
}

#[test]
fn returns_nothing_when_the_turn_carries_no_user() {
    with_store(|store| {
        record(&store.storage, "traj_alice", USER, PROJECT);
        let found = insights_for(&store.storage, None, Some(PROJECT), None);
        assert!(found.matched_trajectory_ids.is_empty());
    });
}

#[test]
fn does_not_let_another_users_newer_rows_crowd_out_the_owners_within_the_limit() {
    with_store(|store| {
        record(&store.storage, "traj_alice_old", USER, PROJECT);
        for i in 0..5 {
            create(
                &store.storage,
                &Row {
                    id: &format!("traj_bob_{i}"),
                    chat: "chat-bob",
                    run: &format!("taskrun-bob-{i}"),
                    branch: "bob branch",
                    verifier: "bob verifier",
                    world: "x",
                    age: 100.0 - f64::from(i),
                    user: Some("user-b"),
                    ..ROW
                },
            );
        }
        let found = insights_for(&store.storage, Some(USER), Some(PROJECT), Some(3.0));
        assert_eq!(found.matched_trajectory_ids, ["traj_alice_old"]);
    });
}

#[test]
fn reads_replay_candidates_without_their_steps() {
    with_store(|store| {
        record(&store.storage, "traj_alice", USER, PROJECT);
        let candidates = store
            .storage
            .get_replay_trajectories_for_owner(&ReplayQuery {
                user_id: USER.to_owned(),
                project_id: Some(PROJECT.to_owned()),
                limit: 5.0,
            })
            .unwrap();
        assert_eq!(candidates[0].id.as_str(), "traj_alice");
        // `TrajectoryReplayCandidate` has no `steps`: this destructuring names every member.
        let sb_contracts::learning::types::TrajectoryReplayCandidate {
            id: _,
            task_description: _,
            outcome: _,
            created_at: _,
        } = &candidates[0];
    });
}

#[test]
fn shows_a_legacy_row_with_no_recorded_owner_to_nobody_without_rewriting_it() {
    sb_rt::run(async {
        lrn2_b::pin_clock();
        let dir = sb_replay::TempDir::new().unwrap();
        let path = dir.join("legacy-learning.db");
        let db = Db::spawn().unwrap();
        let legacy = Row {
            id: "traj_legacy",
            branch: "legacy branch",
            verifier: "legacy verifier",
            world: "x",
            user: None,
            project: None,
            ..ROW
        };
        let raw = json::parse(&trajectory_json(&legacy)).unwrap();
        let created = NOW - legacy.age;
        let text = |key: &str| json::Value::from(json::stringify(raw.get(key).unwrap()).unwrap());
        let params: Vec<json::Value> = vec![
            "traj_legacy".into(),
            "session-1".into(),
            "chat-legacy".into(),
            "taskrun-legacy".into(),
            TASK.into(),
            text("steps"),
            text("outcome"),
            "[]".into(),
            json::Value::Number(created),
            json::Value::Number(0.0),
        ];
        let handle = db.open(&path).unwrap();
        db.with(&handle, move |c| {
            sb_sqlite::exec(
                c,
                "CREATE TABLE trajectories (
                  id TEXT PRIMARY KEY,
                  session_id TEXT NOT NULL,
                  chat_id TEXT,
                  task_run_id TEXT,
                  task_description TEXT NOT NULL,
                  steps TEXT NOT NULL,
                  outcome TEXT NOT NULL,
                  applied_instinct_ids TEXT NOT NULL,
                  created_at INTEGER NOT NULL,
                  processed INTEGER NOT NULL DEFAULT 0
                );",
            )?;
            sb_sqlite::run(
                c,
                "INSERT INTO trajectories VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                &params,
            )
        })
        .unwrap();
        db.close(&handle).unwrap();

        let storage = LearningStorage::with_strada_home(db, path, dir.join("home"));
        storage.initialize().unwrap();

        let kept = storage.get_trajectory("traj_legacy").unwrap().unwrap();
        assert_eq!(kept.task_description, JsString::from(TASK));
        assert_eq!(kept.user_id, None);
        assert_eq!(kept.project_id, None);
        assert!(for_owner(&storage).matched_trajectory_ids.is_empty());
        let for_b = insights_for(&storage, Some("user-b"), None, None);
        assert!(for_b.matched_trajectory_ids.is_empty());
        storage.close().unwrap();
    })
    .unwrap();
}

/// What the context builder holds of the retriever.
trait ReplayInsights {
    fn insights(&self, params: &InsightsParams) -> Vec<JsString>;
}

impl ReplayInsights for TrajectoryReplayRetriever {
    fn insights(&self, params: &InsightsParams) -> Vec<JsString> {
        self.get_insights_for_task(params).unwrap().insights
    }
}

/// A stand-in for `buildTrajectoryReplayMemoryLayer` of the unported context builder.
fn replay_layer(replay: &dyn ReplayInsights, message: &str, user: &str) -> String {
    let lines: Vec<String> = replay
        .insights(&InsightsParams {
            task_description: message.into(),
            project_world_fingerprint: None,
            max_insights: Some(2.0),
            user_id: Some(user.to_owned()),
            project_id: Some(PROJECT.to_owned()),
        })
        .iter()
        .map(|line| format!("- {}", line.to_string_lossy()))
        .collect();
    lines.join("\n")
}

#[test]
fn the_per_turn_context_build_asks_for_the_turns_own_user_and_project() {
    with_store(|store| {
        record(&store.storage, "traj_alice", USER, PROJECT);
        let replay = TrajectoryReplayRetriever::new(store.storage.clone(), None);
        assert!(replay_layer(&replay, TASK, USER).contains("branch of traj_alice"));
        assert!(!replay_layer(&replay, TASK, "user-b").contains("traj_alice"));
    });
}

#[test]
fn records_the_route_level_owner_so_it_reaches_that_owner_and_nobody_else() {
    // The task planner and the learning pipeline are not ported. This is the row they write at
    // route level: the route's owner, no steps and no replay context.
    with_store(|store| {
        let text = format!(
            r#"{{"id":"traj_route","sessionId":"session-a","chatId":"chat-a",
            "userId":"{USER}","projectId":"{PROJECT}",
            "taskDescription":"Fix Unity editor crash during level generation","steps":[],
            "outcome":{{"success":true,"totalSteps":0,"hadErrors":false,"errorCount":0,
            "durationMs":0,"completionRate":1}},
            "appliedInstinctIds":[],"createdAt":{NOW},"processed":false}}"#
        );
        store
            .storage
            .create_trajectory(records::trajectory(&json::parse(&text).unwrap()))
            .unwrap();
        store.storage.flush().unwrap();
        assert_eq!(for_owner(&store.storage).matched_trajectory_ids.len(), 1);
        let for_b = insights_for(&store.storage, Some("user-b"), Some(PROJECT), None);
        assert!(for_b.matched_trajectory_ids.is_empty());
    });
}
