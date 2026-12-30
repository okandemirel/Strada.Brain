//! `dashboard/monitor-activity.scope.test.ts` and `monitor-read-scope.test.ts`: what each
//! identity of a shared instance reads of the monitor and the goals.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;
mod w10_web3_server_support;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::core::event_bus::typed_event_bus;
use sb_contracts::dashboard::task_feed::{TaskFeed, TaskManagerEvent};
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::{MonitorAgentActivity, WorkspaceEvent};
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_rt::{NodeEmitter, Thrown};
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};
use sb_web::dashboard::server::{CoreServices, ExtendedServices};
use sb_web::dashboard::task_workspace_bridge::TaskWorkspaceBridge;
use serde_json::{Value, json};

use w10_web3_server_support::fakes::{Tasks, task};
use w10_web3_server_support::*;

fn case<F: std::future::Future<Output = ()> + 'static>(body: F) {
    sb_rt::run(async {
        shared_instance();
        body.await;
    })
    .unwrap();
}

fn listening() -> Server {
    Setup {
        bind_host: Some("127.0.0.1".to_owned()),
        allowed_hosts: Some(Vec::new()),
        ..Default::default()
    }
    .build()
}

/// `GET path` as `profile`, or with no identity.
async fn read(port: u16, path: &str, profile: Option<&str>) -> Reply {
    let identity = profile.map(as_profile).unwrap_or_default();
    send(port, "GET", path, &identity, "").await
}

#[derive(Default)]
struct Feed(NodeEmitter<TaskManagerEvent, Thrown>);

impl TaskFeed for Feed {
    fn events(&self) -> &NodeEmitter<TaskManagerEvent, Thrown> {
        &self.0
    }
}

fn activity(bus: &WorkspaceBus, action: &str, detail: &str, at: f64, conversation: Option<&str>) {
    bus.emit(&WorkspaceEvent::MonitorAgentActivity(
        MonitorAgentActivity {
            task_id: None,
            action: action.to_owned(),
            tool: None,
            detail: detail.into(),
            timestamp: at,
            conversation_id: conversation.map(str::to_owned),
        },
    ));
}

/// A server whose activity log holds a task of each identity and one entry of nobody's,
/// brought there through the task bridge and the workspace bus.
async fn busy() -> (Server, u16, TaskWorkspaceBridge) {
    let s = listening();
    let bus: WorkspaceBus = typed_event_bus();
    s.server.set_workspace_bus(bus.clone());
    let tasks = Rc::new(Feed::default());
    let bridge = TaskWorkspaceBridge::new(tasks.clone(), bus.clone());
    bridge.start();
    let port = s.listen().await;
    for (id, chat, who, title) in [
        (
            "task-owner",
            "chat-owner",
            OWNER,
            "the owner's private request",
        ),
        (
            "task-guest",
            "chat-guest",
            GUEST,
            "the guest's private request",
        ),
    ] {
        tasks
            .0
            .emit(&TaskManagerEvent::Created {
                id: id.to_owned(),
                chat_id: Some(chat.to_owned()),
                user_id: Some(who.to_owned()),
                title: Some(title.into()),
                prompt: Some(title.into()),
            })
            .unwrap();
    }
    // Nobody's: a supervisor update names no identity and stays visible to all.
    activity(&bus, "supervisor_update", "Stage: analysis", 1.0, None);
    (s, port, bridge)
}

#[test]
fn does_not_hand_the_owner_the_guests_request_nor_the_guest_the_owners() {
    case(async {
        let (s, port, bridge) = busy().await;
        for (who, own, other) in [(OWNER, "owner", "guest"), (GUEST, "guest", "owner")] {
            let reply = read(port, "/api/monitor/activity", Some(who)).await;
            assert_eq!(reply.status, 200);
            let body = reply.text();
            assert!(
                body.contains(&format!("the {own}'s private request")),
                "{body}"
            );
            assert!(
                !body.contains(&format!("the {other}'s private request")),
                "{body}"
            );
            assert!(body.contains("Stage: analysis"), "{body}");
        }
        bridge.stop();
        s.stop().await;
    });
}

#[test]
fn applies_the_limit_to_what_the_reader_may_see_not_to_the_whole_ring() {
    case(async {
        let (s, port, bridge) = busy().await;
        let reply = read(port, "/api/monitor/activity?limit=2", Some(OWNER)).await;
        let details: Vec<Value> = reply.json()["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["detail"].clone())
            .collect();
        assert_eq!(
            details,
            [
                json!("Task started: the owner's private request"),
                json!("Stage: analysis")
            ]
        );
        bridge.stop();
        s.stop().await;
    });
}

fn node(id: &str, task: &str, parent: Option<&str>) -> GoalNode {
    GoalNode {
        id: id.to_owned(),
        parent_id: parent.map(str::to_owned),
        task: task.into(),
        depends_on: Vec::new(),
        depth: if parent.is_some() { 1.0 } else { 0.0 },
        status: GoalStatus::Executing,
        result: None,
        error: None,
        created_at: 1.0,
        updated_at: 1.0,
        started_at: None,
        completed_at: None,
        retry_count: None,
        redecomposition_count: None,
        review_status: None,
        review_iterations: None,
    }
}

fn tree(root: &str, session: &str, secret: &str) -> GoalTree {
    let child = format!("{root}-child");
    let mut nodes = GoalNodes::new();
    nodes.set(
        root.to_owned(),
        node(root, &format!("root of {secret}"), None),
    );
    nodes.set(child.clone(), node(&child, secret, Some(root)));
    GoalTree {
        root_id: root.to_owned(),
        session_id: session.to_owned(),
        task_description: format!("plan: {secret}").into(),
        nodes,
        created_at: 1.0,
        plan_summary: None,
    }
}

/// The trees, stored so that the owner's is the newest.
async fn goals(s: &Server, trees: &[GoalTree]) -> Rc<GoalStorage> {
    let db = sb_sqlite::Db::spawn().unwrap();
    let mut storage = GoalStorage::new(db, s.home.join("goals.db")).with_strada_home(s.home.path());
    storage.initialize().unwrap();
    for tree in trees {
        storage.upsert_tree(tree, Some("executing")).unwrap();
        sb_rt::sleep(3.0).await;
    }
    Rc::new(storage)
}

/// A server over the owner's, the guest's and a Telegram chat's trees.
async fn boards(with_goals: bool) -> (Server, u16) {
    let s = listening();
    let storage = goals(
        &s,
        &[
            tree("root-tg", "123456789", "telegram chat plan"),
            tree("root-guest", GUEST, "guest own plan"),
            tree("root-owner", OWNER, "owner private plan"),
        ],
    )
    .await;
    if with_goals {
        s.server.register_services(CoreServices {
            goal_storage: Some(storage),
            ..Default::default()
        });
    }
    let standalone = |id: &str, chat: &str, who: &str, title: &str, updated: f64| {
        let mut one = task(id, chat, "web", title);
        one.user_id = Some(who.to_owned());
        one.updated_at = updated;
        one
    };
    s.server.register_extended_services(ExtendedServices {
        task_manager: Some(Rc::new(Tasks {
            tasks: vec![
                standalone("task-owner", "chat-o", OWNER, "owner task text", 3.0),
                standalone("task-guest", "chat-g", GUEST, "guest task text", 2.0),
            ],
            foreground: 0.0,
        })),
        ..Default::default()
    });
    let port = s.listen().await;
    (s, port)
}

#[test]
fn dag_and_tasks_hand_a_guest_its_own_tree_never_the_newer_owner_tree() {
    case(async {
        let (s, port) = boards(true).await;
        let dag = read(port, "/api/monitor/dag", Some(GUEST)).await;
        assert_eq!(dag.status, 200);
        assert!(dag.text().contains("guest own plan"), "{}", dag.text());
        assert!(!dag.text().contains("owner private plan"));
        let tasks = read(port, "/api/monitor/tasks", Some(GUEST)).await;
        assert!(tasks.text().contains("guest own plan"), "{}", tasks.text());
        assert!(!tasks.text().contains("owner private plan"));
        s.stop().await;
    });
}

#[test]
fn naming_another_identitys_root_or_node_answers_like_an_unknown_one() {
    case(async {
        let (s, port) = boards(true).await;
        let tasks = read(port, "/api/monitor/tasks?rootId=root-owner", Some(GUEST)).await;
        assert!(!tasks.text().contains("owner private plan"));
        let detail = read(port, "/api/monitor/task/root-owner-child", Some(GUEST)).await;
        assert_eq!(detail.status, 404);
        assert!(!detail.text().contains("owner private plan"));
        s.stop().await;
    });
}

#[test]
fn the_owner_is_not_given_the_guests_boards_either() {
    case(async {
        let (s, port) = boards(true).await;
        let detail = read(port, "/api/monitor/task/root-guest-child", Some(OWNER)).await;
        assert_eq!(detail.status, 404);
        let own = read(port, "/api/monitor/task/root-owner-child", Some(OWNER)).await;
        assert!(own.text().contains("owner private plan"), "{}", own.text());
        s.stop().await;
    });
}

/// A page's POST of the export, as `profile`.
async fn export(port: u16, profile: &str) -> Reply {
    post_as(port, "/api/monitor/export", Some(profile), "").await
}

#[test]
fn the_export_carries_only_the_readers_own_boards() {
    case(async {
        let (s, port) = boards(true).await;
        let out = export(port, GUEST).await;
        assert!(out.text().contains("guest own plan"), "{}", out.text());
        assert!(!out.text().contains("owner private plan"));
        s.stop().await;
    });
}

#[test]
fn leaves_another_identitys_review_entry_out_of_the_owners_report() {
    case(async {
        let s = listening();
        let bus: WorkspaceBus = typed_event_bus();
        s.server.set_workspace_bus(bus.clone());
        let storage = goals(&s, &[tree("root-owner", OWNER, "the owner's goal")]).await;
        s.server.register_services(CoreServices {
            goal_storage: Some(storage),
            ..Default::default()
        });
        let port = s.listen().await;
        let finding = "owner review: the owner's finding";
        let secret = "guest review: the guest's secret finding";
        activity(&bus, "review_result", finding, 1.0, Some(OWNER));
        activity(&bus, "review_result", secret, 2.0, Some(GUEST));
        let out = export(port, OWNER).await;
        assert_eq!(out.status, 200);
        assert!(out.text().contains("the owner's finding"), "{}", out.text());
        assert!(!out.text().contains("the guest's secret finding"));
        s.stop().await;
    });
}

#[test]
fn standalone_tasks_are_scoped_the_same_way() {
    case(async {
        let (s, port) = boards(false).await;
        let tasks = read(port, "/api/monitor/tasks", Some(GUEST)).await;
        assert!(tasks.text().contains("guest task text"), "{}", tasks.text());
        assert!(!tasks.text().contains("owner task text"));
        s.stop().await;
    });
}

#[test]
fn an_unidentified_caller_sees_only_boards_that_belong_to_no_web_identity() {
    case(async {
        let (s, port) = boards(true).await;
        let dag = read(port, "/api/monitor/dag", None).await;
        assert!(dag.text().contains("telegram chat plan"), "{}", dag.text());
        assert!(!dag.text().contains("owner private plan"));
        assert!(!dag.text().contains("guest own plan"));
        s.stop().await;
    });
}

#[test]
fn goals_by_session_and_root_id_withhold_another_identitys_trees() {
    case(async {
        let (s, port) = boards(true).await;
        let trees = async |query: &str| {
            let reply = read(port, &format!("/api/goals?{query}"), Some(GUEST)).await;
            reply.json()["trees"].as_array().unwrap().len()
        };
        assert_eq!(trees(&format!("session={OWNER}")).await, 0);
        assert_eq!(trees("rootId=root-owner").await, 0);
        assert_eq!(trees(&format!("session={GUEST}")).await, 1);
        // A conversation scope that is not of the web is nobody's private traffic.
        assert_eq!(trees("rootId=root-tg").await, 1);
        s.stop().await;
    });
}

/// Identities whose count cannot be read.
struct Locked;

impl InstanceIdentityStoreView for Locked {
    fn verify(&self, profile_id: &str, profile_token: &str) -> Result<bool, AppError> {
        Identities(&[OWNER, GUEST]).verify(profile_id, profile_token)
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        Ok(Some(OWNER.to_owned()))
    }
    fn has(&self, profile_id: &str) -> Result<bool, AppError> {
        Identities(&[OWNER, GUEST]).has(profile_id)
    }
    fn count(&self) -> Result<f64, AppError> {
        Err(AppError::new("database is locked"))
    }
}

#[test]
fn answers_503_when_the_identity_state_cannot_be_read() {
    case(async {
        let (s, port) = boards(true).await;
        set_instance_identity_store(Some(Rc::new(Locked)));
        for path in ["/api/monitor/dag", "/api/goals?rootId=root-guest"] {
            assert_eq!(read(port, path, Some(GUEST)).await.status, 503, "{path}");
        }
        s.stop().await;
    });
}
