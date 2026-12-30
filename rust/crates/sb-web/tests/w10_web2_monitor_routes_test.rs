//! `tests/unit/monitor-routes.test.ts` and `dashboard/monitor-routes.ownership.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]
#![allow(dead_code)]

mod common;
mod w10_web2_monitor_support;

use std::cell::RefCell;
use std::rc::Rc;

use common::TempDir;
use common::web::{Reply, get, http};
use sb_contracts::core::event_bus::typed_event_bus;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::{MonitorGateResponse, WorkspaceEvent};
use sb_contracts::goals::types::{GoalStatus, GoalTree};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_rt::{BusListener, Handled};
use sb_security::channels::web::instance_authorization::set_instance_identity_store;
use sb_sqlite::Db;
use sb_web::dashboard::monitor_routes::{MonitorActivityEntry, MonitorActivityLog};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use w10_web2_monitor_support::http::{Broken, Route, Tasks, start, task, use_identities};
use w10_web2_monitor_support::{node, tree};

const OWNER: &str = "owner-profile";
const GUEST: &str = "guest-profile";
const ISSUED: &[&str] = &[OWNER, GUEST];

/// Runs a case on an instance that has issued no identity.
fn case<F: Future<Output = ()> + 'static>(body: F) {
    sb_rt::run(async {
        use_identities(&[]);
        body.await;
        set_instance_identity_store(None);
    })
    .unwrap();
}

fn mock_tree() -> GoalTree {
    let mut root = node("root-1", None, "Root task", 0.0, &[]);
    root.status = GoalStatus::Executing;
    let mut child = node("node-1", Some("root-1"), "Child task", 1.0, &[]);
    child.retry_count = Some(0.0);
    let mut goals = tree(vec![root, child], "Test goal");
    goals.root_id = "root-1".to_owned();
    goals.session_id = "sess-1".to_owned();
    goals
}

/// A real goal store holding `trees`, each of them unfinished.
fn storage(trees: &[GoalTree]) -> (Rc<GoalStorage>, TempDir) {
    let dir = TempDir::new("w10-web2-goals-");
    let mut storage =
        GoalStorage::new(Db::spawn().unwrap(), dir.join("goals.db")).with_strada_home(dir.path());
    storage.initialize().unwrap();
    for goals in trees {
        storage.upsert_tree(goals, Some("executing")).unwrap();
    }
    (Rc::new(storage), dir)
}

async fn answer(route: Route, path: &str) -> Reply {
    let (server, _) = start(route);
    let reply = get(server.port(), path, &[]).await;
    server.close();
    reply
}

fn with_storage(trees: &[GoalTree]) -> (Route, TempDir) {
    let (store, dir) = storage(trees);
    let route = Route {
        storage: Some(store),
        ..Route::default()
    };
    (route, dir)
}

fn with_tasks(tasks: Tasks) -> Route {
    Route {
        tasks: Some(Rc::new(tasks)),
        ..Route::default()
    }
}

/// A bus and the gate decisions heard on it.
fn heard_bus() -> (WorkspaceBus, Rc<RefCell<Vec<MonitorGateResponse>>>) {
    let bus: WorkspaceBus = typed_event_bus();
    let heard = Rc::new(RefCell::new(Vec::new()));
    let seen = heard.clone();
    let listener: BusListener<WorkspaceEvent> = Rc::new(move |event: &WorkspaceEvent| {
        if let WorkspaceEvent::MonitorGateResponse(response) = event {
            seen.borrow_mut().push(response.clone());
        }
        Handled::Done(Ok(()))
    });
    bus.on("monitor:gate_response", &listener);
    (bus, heard)
}

async fn post(route: Route, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
    let (server, _) = start(route);
    let reply = http(server.port(), "POST", path, headers, body.as_bytes()).await;
    server.close();
    reply
}

fn with_bus(bus: &WorkspaceBus) -> Route {
    Route {
        bus: Some(bus.clone()),
        ..Route::default()
    }
}

/// `returns false for non-monitor routes`
#[test]
fn other_routes_are_not_handled() {
    case(async {
        let (server, handled) = start(Route::default());
        get(server.port(), "/api/config", &[]).await;
        assert_eq!(handled.get(), Some(false));
        server.close();
    });
}

/// `GET /api/monitor/dag returns null when no goalStorage`
#[test]
fn dag_is_null_without_storage() {
    case(async {
        let reply = answer(Route::default(), "/api/monitor/dag").await;
        assert_eq!((reply.status, reply.json()), (200, json!({"dag": null})));
    });
}

/// `GET /api/monitor/dag returns null when no active trees`
#[test]
fn dag_is_null_without_active_trees() {
    case(async {
        let (route, _dir) = with_storage(&[]);
        let reply = answer(route, "/api/monitor/dag").await;
        assert_eq!((reply.status, reply.json()), (200, json!({"dag": null})));
    });
}

/// `GET /api/monitor/dag returns serialized DAG for active tree`
#[test]
fn dag_serializes_the_active_tree() {
    case(async {
        let (route, _dir) = with_storage(&[mock_tree()]);
        let reply = answer(route, "/api/monitor/dag").await;
        assert_eq!(reply.status, 200);
        let dag = reply.json()["dag"].clone();
        assert_eq!(dag["rootId"], "root-1");
        assert_eq!(dag["nodes"].as_array().unwrap().len(), 2);
        assert_eq!(dag["taskDescription"], "Test goal");
    });
}

/// `GET /api/monitor/dag falls back to standalone active tasks when no goal tree is active`
#[test]
fn dag_falls_back_to_standalone_tasks() {
    case(async {
        let route = with_tasks(Tasks(vec![
            task("task-2", "Second task", "executing", 1_500.0),
            task("task-1", "First task", "pending", 1_000.0),
        ]));
        let reply = answer(route, "/api/monitor/dag").await;
        assert_eq!(reply.status, 200);
        let dag = reply.json()["dag"].clone();
        assert_eq!(dag["rootId"], "task-2");
        assert_eq!(dag["taskDescription"], "2 active tasks");
        let nodes: Vec<(Value, Value, Value)> = dag["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| (n["id"].clone(), n["task"].clone(), n["status"].clone()))
            .collect();
        assert_eq!(
            nodes,
            vec![
                (json!("task-2"), json!("Second task"), json!("executing")),
                (json!("task-1"), json!("First task"), json!("pending")),
            ]
        );
    });
}

/// `GET /api/monitor/tasks returns empty array when no goalStorage`
#[test]
fn tasks_are_empty_without_storage() {
    case(async {
        let reply = answer(Route::default(), "/api/monitor/tasks").await;
        assert_eq!((reply.status, reply.json()), (200, json!({"tasks": []})));
    });
}

/// `GET /api/monitor/tasks returns task list (excluding root node)`
#[test]
fn tasks_leave_out_the_root_node() {
    case(async {
        let (route, _dir) = with_storage(&[mock_tree()]);
        let reply = answer(route, "/api/monitor/tasks").await;
        assert_eq!(reply.status, 200);
        let body = reply.json();
        assert_eq!(body["rootId"], "root-1");
        assert_eq!(body["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(body["tasks"][0]["id"], "node-1");
    });
}

/// `GET /api/monitor/tasks returns standalone task details when no goal tree is active`
#[test]
fn tasks_give_standalone_details() {
    case(async {
        let mut alone = task("task-standalone", "Standalone task", "executing", 1_000.0);
        alone.result = Some("Done".into());
        let reply = answer(with_tasks(Tasks(vec![alone])), "/api/monitor/tasks").await;
        assert_eq!(reply.status, 200);
        let body = reply.json();
        assert_eq!(body["rootId"], "task-standalone");
        assert_eq!(body["tasks"].as_array().unwrap().len(), 1);
        let only = &body["tasks"][0];
        assert_eq!(only["id"], "task-standalone");
        assert_eq!(only["task"], "Standalone task");
        assert_eq!(only["status"], "executing");
        assert_eq!(only["reviewStatus"], "none");
        assert_eq!(only["result"], "Done");
    });
}

fn entry(action: &str, tool: Option<&str>, detail: &str, at: f64) -> MonitorActivityEntry {
    MonitorActivityEntry {
        task_id: None,
        action: action.to_owned(),
        tool: tool.map(str::to_owned),
        detail: detail.into(),
        timestamp: at,
        conversation_id: None,
    }
}

/// `GET /api/monitor/activity returns activity entries`
#[test]
fn activity_returns_the_entries() {
    case(async {
        let route = Route::default();
        route
            .log
            .push(entry("tool_execute", Some("read"), "Reading file", 1000.0));
        route
            .log
            .push(entry("tool_execute", Some("write"), "Writing file", 2000.0));
        let reply = answer(route, "/api/monitor/activity").await;
        assert_eq!(reply.status, 200);
        let body = reply.json();
        assert_eq!(body["entries"].as_array().unwrap().len(), 2);
        assert_eq!(body["entries"][0]["tool"], "read");
        assert_eq!(body["entries"][1]["tool"], "write");
    });
}

/// `GET /api/monitor/activity respects limit parameter`
#[test]
fn activity_respects_the_limit() {
    case(async {
        let route = Route::default();
        for i in 0..10 {
            route
                .log
                .push(entry("test", None, &format!("entry {i}"), f64::from(i)));
        }
        let reply = answer(route, "/api/monitor/activity?limit=3").await;
        assert_eq!(reply.status, 200);
        assert_eq!(reply.json()["entries"].as_array().unwrap().len(), 3);
    });
}

async fn decides(url_node: &str, verb: &str, status: &str) {
    let (bus, heard) = heard_bus();
    let reply = post(
        with_bus(&bus),
        &format!("/api/monitor/task/{url_node}/{verb}"),
        &[],
        r#"{"rootId":"root-1"}"#,
    )
    .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.json()["status"], status);
    let heard = heard.borrow();
    assert_eq!(heard.len(), 1);
    assert_eq!(heard[0].action.as_str(), verb);
    assert_eq!(heard[0].node_id, url_node);
}

/// `POST /api/monitor/task/:id/approve emits gate_response`
#[test]
fn approve_emits_a_gate_response() {
    case(decides("node-1", "approve", "approved"));
}

/// `POST /api/monitor/task/:id/skip emits gate_response with skip action`
#[test]
fn skip_emits_a_gate_response() {
    case(decides("node-2", "skip", "skipped"));
}

/// `POST /api/monitor/task/:id/approve keeps a root id the socket cut inside a character`
#[test]
fn approve_keeps_a_root_id_cut_inside_a_character() {
    case(async {
        let (bus, heard) = heard_bus();
        let (server, _) = start(with_bus(&bus));
        let root_id = "kök-ağaç-1";
        let body = format!(r#"{{"rootId":"{root_id}"}}"#).into_bytes();
        // One cut inside `ö` and one inside `ğ`.
        let text = String::from_utf8(body.clone()).unwrap();
        let first = text.find('ö').unwrap() + 1;
        let second = text.find('ğ').unwrap() + 1;
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", server.port()))
            .await
            .unwrap();
        socket
            .write_all(b"POST /api/monitor/task/node-1/approve HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n")
            .await
            .unwrap();
        for chunk in [&body[..first], &body[first..second], &body[second..], b""] {
            socket
                .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                .await
                .unwrap();
            socket.write_all(chunk).await.unwrap();
            socket.write_all(b"\r\n").await.unwrap();
            sb_rt::sleep(5.0).await;
        }
        let mut reply = Vec::new();
        socket.read_to_end(&mut reply).await.unwrap();
        assert!(reply.starts_with(b"HTTP/1.1 200"));
        assert_eq!(heard.borrow().len(), 1);
        assert_eq!(heard.borrow()[0].root_id, root_id.into());
        server.close();
    });
}

async fn refuses_without_a_consumer(url: &str) {
    let bus: WorkspaceBus = typed_event_bus();
    let reply = post(with_bus(&bus), url, &[], r#"{"rootId":"root-1"}"#).await;
    assert_eq!(reply.status, 503);
    assert!(
        sb_js::to_lower_case(reply.json()["error"].as_str().unwrap()).contains("no gate consumer")
    );
}

/// `POST /api/monitor/task/:id/approve answers 503, not "approved", when nothing consumes gate_response`
#[test]
fn approve_without_a_consumer_is_503() {
    case(refuses_without_a_consumer(
        "/api/monitor/task/node-1/approve",
    ));
}

/// `POST /api/monitor/task/:id/skip answers 503 when nothing consumes gate_response`
#[test]
fn skip_without_a_consumer_is_503() {
    case(refuses_without_a_consumer("/api/monitor/task/node-2/skip"));
}

/// `POST /api/monitor/task/:id/approve returns 503 when no workspaceBus`
#[test]
fn approve_without_a_bus_is_503() {
    case(async {
        let reply = post(
            Route::default(),
            "/api/monitor/task/node-1/approve",
            &[],
            "{}",
        )
        .await;
        assert_eq!(reply.status, 503);
        assert_eq!(reply.json()["error"], "Workspace bus not available");
    });
}

/// `returns 404 for unknown /api/monitor/* path`
#[test]
fn an_unknown_monitor_path_is_404() {
    case(async {
        let (server, handled) = start(Route::default());
        let reply = get(server.port(), "/api/monitor/unknown", &[]).await;
        assert_eq!((handled.get(), reply.status), (Some(true), 404));
        server.close();
    });
}

/// `starts empty`
#[test]
fn an_activity_log_starts_empty() {
    let log = MonitorActivityLog::default();
    assert_eq!(log.size(), 0);
    assert!(log.get_recent(50.0).is_empty());
}

/// `pushes and retrieves entries`
#[test]
fn an_activity_log_keeps_what_is_pushed() {
    let log = MonitorActivityLog::default();
    log.push(entry("test", None, "entry 1", 1.0));
    log.push(entry("test", None, "entry 2", 2.0));
    assert_eq!(log.size(), 2);
    assert_eq!(log.get_recent(50.0).len(), 2);
}

/// `caps at 100 entries`
#[test]
fn an_activity_log_is_capped() {
    let log = MonitorActivityLog::default();
    for i in 0..120 {
        log.push(entry("test", None, &format!("entry {i}"), f64::from(i)));
    }
    assert_eq!(log.size(), 100);
    assert_eq!(log.get_recent(1.0)[0].detail.to_string_lossy(), "entry 119");
}

/// `getRecent respects limit parameter`
#[test]
fn recent_entries_respect_the_limit() {
    let log = MonitorActivityLog::default();
    for i in 0..10 {
        log.push(entry("test", None, &format!("entry {i}"), f64::from(i)));
    }
    let recent = log.get_recent(3.0);
    assert_eq!(recent.len(), 3);
    assert_eq!(recent[0].detail.to_string_lossy(), "entry 7");
}

// ─── gate decisions belong to the task's identity ────────────────────────────

fn owned_tasks() -> Tasks {
    let mut owned = task("task-owner", "the owner's run", "executing", 1.0);
    owned.chat_id = "chat-owner".to_owned();
    owned.user_id = Some(OWNER.to_owned());
    Tasks(vec![owned])
}

/// One server over the owner's one task, with what was decided.
struct Gate {
    server: sb_web::channels::web::transport::http::Server,
    heard: Rc<RefCell<Vec<MonitorGateResponse>>>,
}

impl Gate {
    fn new() -> Self {
        let (bus, heard) = heard_bus();
        let (server, _) = start(Route {
            bus: Some(bus),
            ..with_tasks(owned_tasks())
        });
        Gate { server, heard }
    }

    async fn call(&self, path: &str, profile: Option<&str>) -> Reply {
        let token = profile.map(|p| format!("token-{p}"));
        let headers: Vec<(&str, &str)> = match (profile, &token) {
            (Some(id), Some(token)) => vec![
                ("x-strada-profile-id", id),
                ("x-strada-profile-token", token.as_str()),
            ],
            _ => Vec::new(),
        };
        http(
            self.server.port(),
            "POST",
            path,
            &headers,
            br#"{"rootId":"root-1"}"#,
        )
        .await
    }
}

/// `refuses a guest approving or skipping the owner's task, and emits nothing`
#[test]
fn a_guest_decides_nothing_on_the_owners_task() {
    case(async {
        use_identities(ISSUED);
        let gate = Gate::new();
        let approve = gate
            .call("/api/monitor/task/task-owner/approve", Some(GUEST))
            .await;
        assert_eq!(approve.status, 403);
        assert!(approve.text().contains(GUEST));
        let skip = gate
            .call("/api/monitor/task/task-owner/skip", Some(GUEST))
            .await;
        assert_eq!(skip.status, 403);
        assert!(gate.heard.borrow().is_empty());
        gate.server.close();
    });
}

/// `lets the owner decide its own task's gate`
#[test]
fn the_owner_decides_its_own_task() {
    case(async {
        use_identities(ISSUED);
        let gate = Gate::new();
        let approve = gate
            .call("/api/monitor/task/task-owner/approve", Some(OWNER))
            .await;
        assert_eq!(approve.status, 200);
        assert_eq!(gate.heard.borrow().len(), 1);
        assert_eq!(gate.heard.borrow()[0].action.as_str(), "approve");
        gate.server.close();
    });
}

/// `refuses an unattributed decision once the instance has an owner`
#[test]
fn an_unattributed_decision_is_refused() {
    case(async {
        use_identities(ISSUED);
        let gate = Gate::new();
        let approve = gate
            .call("/api/monitor/task/task-owner/approve", None)
            .await;
        assert_eq!(approve.status, 403);
        assert!(gate.heard.borrow().is_empty());
        gate.server.close();
    });
}

/// `treats a task whose owner cannot be established as the instance's: the owner decides, a guest does not`
#[test]
fn an_ownerless_task_is_the_instances() {
    case(async {
        use_identities(ISSUED);
        let gate = Gate::new();
        let refused = gate
            .call("/api/monitor/task/node-1/approve", Some(GUEST))
            .await;
        assert_eq!(refused.status, 403);
        assert!(gate.heard.borrow().is_empty());
        let allowed = gate
            .call("/api/monitor/task/node-1/approve", Some(OWNER))
            .await;
        assert_eq!(allowed.status, 200);
        assert_eq!(gate.heard.borrow().len(), 1);
        gate.server.close();
    });
}

/// `answers 503 rather than guessing when the identity state cannot be read`
#[test]
fn an_unreadable_identity_store_is_503() {
    case(async {
        set_instance_identity_store(Some(Rc::new(Broken)));
        let gate = Gate::new();
        let approve = gate
            .call("/api/monitor/task/task-owner/approve", Some(OWNER))
            .await;
        assert_eq!(approve.status, 503);
        assert!(gate.heard.borrow().is_empty());
        gate.server.close();
    });
}

/// `keeps an instance that has issued no identity working with no headers`
#[test]
fn an_instance_without_identities_needs_no_headers() {
    case(async {
        let gate = Gate::new();
        let approve = gate
            .call("/api/monitor/task/task-owner/approve", None)
            .await;
        assert_eq!(approve.status, 200);
        assert_eq!(gate.heard.borrow().len(), 1);
        gate.server.close();
    });
}
