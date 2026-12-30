//! `tests/unit/monitor-bridge.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::core::event_bus::typed_event_bus;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::*;
use sb_web::dashboard::monitor_bridge::MonitorBridge;
use serde_json::Value;

type Frames = Rc<RefCell<Vec<String>>>;

/// A bus and a started bridge that keeps what it broadcasts.
fn setup() -> (WorkspaceBus, MonitorBridge, Frames) {
    let (bus, bridge, frames) = unstarted();
    bridge.start();
    (bus, bridge, frames)
}

fn unstarted() -> (WorkspaceBus, MonitorBridge, Frames) {
    let bus: WorkspaceBus = typed_event_bus();
    let frames = Frames::default();
    let sent = frames.clone();
    let bridge = MonitorBridge::new(
        bus.clone(),
        Rc::new(move |frame| {
            sent.borrow_mut().push(frame);
            Ok(())
        }),
    );
    (bus, bridge, frames)
}

fn parsed(frames: &Frames) -> Vec<Value> {
    frames
        .borrow()
        .iter()
        .map(|frame| serde_json::from_str(frame).unwrap())
        .collect()
}

/// The `origin` of each frame, `None` where it has no such member.
fn origins(frames: &Frames) -> Vec<Option<String>> {
    parsed(frames)
        .iter()
        .map(|f| f.get("origin").map(|o| o.as_str().unwrap().to_owned()))
        .collect()
}

fn some(names: &[&str]) -> Vec<Option<String>> {
    names.iter().map(|n| Some((*n).to_owned())).collect()
}

fn types(frames: &Frames) -> Vec<String> {
    parsed(frames)
        .iter()
        .map(|f| f["type"].as_str().unwrap().to_owned())
        .collect()
}

fn card(id: &str) -> DagNodeShape {
    DagNodeShape {
        id: id.to_owned(),
        task: "Do thing".into(),
        status: "pending".to_owned(),
        review_status: "none".to_owned(),
        depth: 1.0,
        depends_on: Vec::new(),
    }
}

fn dag(bus: &WorkspaceBus, root: &str, nodes: &[&str], conversation: Option<&str>) {
    bus.emit(&WorkspaceEvent::MonitorDagInit(MonitorDag {
        root_id: root.to_owned(),
        nodes: nodes.iter().map(|id| card(id)).collect(),
        edges: Vec::new(),
        conversation_id: conversation.map(str::to_owned),
    }));
}

fn update(bus: &WorkspaceBus, root: &str, node: &str, status: &str) {
    bus.emit(&WorkspaceEvent::MonitorTaskUpdate(MonitorTaskUpdate {
        root_id: root.to_owned(),
        node_id: node.to_owned(),
        status: status.to_owned(),
        output: None,
        error: None,
        review_status: None,
        agent_id: None,
        phase: None,
        progress: None,
        elapsed: None,
        started_at: None,
        completed_at: None,
        conversation_id: None,
    }));
}

fn substep(bus: &WorkspaceBus, root: &str, node: &str) {
    bus.emit(&WorkspaceEvent::MonitorSubstep(MonitorSubstep {
        root_id: root.to_owned(),
        node_id: node.to_owned(),
        substep: Substep {
            id: "s".to_owned(),
            label: "writing".into(),
            status: SubstepStatus::Active,
            order: 1.0,
            files: None,
        },
    }));
}

fn narrative(bus: &WorkspaceBus, node: &str, text: &str) {
    bus.emit(&WorkspaceEvent::ProgressNarrative(ProgressNarrative {
        node_id: Some(node.to_owned()),
        conversation_id: None,
        narrative: text.into(),
        lang: "en".to_owned(),
        milestone: None,
    }));
}

fn activity(bus: &WorkspaceBus, task: Option<&str>) {
    bus.emit(&WorkspaceEvent::MonitorAgentActivity(
        MonitorAgentActivity {
            task_id: task.map(str::to_owned),
            action: "tool_execute".to_owned(),
            tool: Some("readFile".to_owned()),
            detail: "Reading config".into(),
            timestamp: 1000.0,
            conversation_id: None,
        },
    ));
}

fn mode_suggest(bus: &WorkspaceBus) {
    bus.emit(&WorkspaceEvent::WorkspaceModeSuggest(
        WorkspaceModeSuggest {
            mode: "monitor".to_owned(),
            reason: "Goal started".into(),
            conversation_id: None,
        },
    ));
}

/// `broadcasts monitor:task_update events after start()`
#[test]
fn broadcasts_task_updates_after_start() {
    let (bus, _bridge, frames) = setup();
    dag(&bus, "root-1", &["node-1"], None);
    update(&bus, "root-1", "node-1", "executing");
    assert_eq!(frames.borrow().len(), 2);
    let frame = &parsed(&frames)[1];
    assert_eq!(frame["type"], "monitor:task_update");
    assert_eq!(frame["payload"]["rootId"], "root-1");
    assert_eq!(frame["payload"]["nodeId"], "node-1");
    assert!(frame["timestamp"].is_number());
}

/// `stamps the emitting conversation scope as the frame origin`
#[test]
fn stamps_the_conversation_as_origin() {
    let (bus, _bridge, frames) = setup();
    dag(&bus, "ep-1", &[], Some("profile-A"));
    assert_eq!(origins(&frames), some(&["profile-A"]));
}

/// `carries the origin over to a rootId-only incremental of the same root`
#[test]
fn an_incremental_carries_the_root_origin() {
    let (bus, _bridge, frames) = setup();
    dag(&bus, "ep-1", &[], Some("profile-A"));
    substep(&bus, "ep-1", "n1");
    assert_eq!(origins(&frames), some(&["profile-A", "profile-A"]));
}

/// `keeps two profiles' roots apart`
#[test]
fn two_roots_are_apart() {
    let (bus, _bridge, frames) = setup();
    dag(&bus, "ep-A", &[], Some("profile-A"));
    dag(&bus, "ep-B", &[], Some("profile-B"));
    substep(&bus, "ep-B", "n1");
    substep(&bus, "ep-A", "n2");
    assert_eq!(
        origins(&frames),
        some(&["profile-A", "profile-B", "profile-B", "profile-A"])
    );
}

/// `stamps no origin on a frame that names neither a conversation nor a board`
#[test]
fn no_origin_without_conversation_or_board() {
    let (bus, _bridge, frames) = setup();
    mode_suggest(&bus);
    activity(&bus, None);
    assert_eq!(origins(&frames), vec![None, None]);
}

/// `withholds a conversation-scoped frame whose board was never declared`
#[test]
fn withholds_an_undeclared_board() {
    let (bus, _bridge, frames) = setup();
    substep(&bus, "never-seen", "n1");
    narrative(&bus, "never-seen-node", "x");
    update(&bus, "never-seen", "n1", "executing");
    assert!(frames.borrow().is_empty());
}

/// `keeps broadcasting the incrementals of a board declared with no scope`
#[test]
fn an_unscoped_board_keeps_broadcasting() {
    let (bus, _bridge, frames) = setup();
    dag(&bus, "cli-root", &["c1"], None);
    substep(&bus, "cli-root", "c1");
    narrative(&bus, "c1", "step 1/3");
    assert_eq!(origins(&frames), vec![None, None, None]);
}

/// `attributes a nodeId-only frame to the board that declared the node`
#[test]
fn attributes_a_node_only_frame() {
    let (bus, _bridge, frames) = setup();
    dag(&bus, "ep-A", &["goal-1", "goal-2"], Some("profile-A"));
    narrative(&bus, "goal-2", "Aşama: ship the thing");
    assert_eq!(origins(&frames), some(&["profile-A", "profile-A"]));
}

/// `keeps two profiles' nodeId-only narratives apart`
#[test]
fn two_profiles_narratives_are_apart() {
    let (bus, _bridge, frames) = setup();
    dag(&bus, "ep-A", &["a1"], Some("profile-A"));
    dag(&bus, "ep-B", &["b1"], Some("profile-B"));
    narrative(&bus, "b1", "B");
    narrative(&bus, "a1", "A");
    assert_eq!(origins(&frames)[2..], some(&["profile-B", "profile-A"]));
}

/// `learns a node from a rootId-only frame whose root is already attributed`
#[test]
fn learns_a_node_from_an_incremental() {
    let (bus, _bridge, frames) = setup();
    dag(&bus, "ep-A", &[], Some("profile-A"));
    update(&bus, "ep-A", "late-node", "executing");
    narrative(&bus, "late-node", "x");
    assert_eq!(origins(&frames)[2..], some(&["profile-A"]));
}

/// `withholds a narrative for a nodeId the bridge has never seen declared`
#[test]
fn withholds_a_stranger_node() {
    let (bus, _bridge, frames) = setup();
    dag(&bus, "ep-A", &["a1"], Some("profile-A"));
    narrative(&bus, "stranger", "x");
    assert_eq!(frames.borrow().len(), 1);
}

/// `keeps attribution for every node of a 201-node board`
#[test]
fn a_201_node_board_is_kept_whole() {
    let (bus, _bridge, frames) = setup();
    let names: Vec<String> = (0..201).map(|i| format!("n{i}")).collect();
    let nodes: Vec<&str> = names.iter().map(String::as_str).collect();
    dag(&bus, "ep-A", &nodes, Some("profile-A"));
    narrative(&bus, "n0", "Alice: ship the secret thing");
    narrative(&bus, "n200", "Alice: last node");
    assert_eq!(origins(&frames)[1..], some(&["profile-A", "profile-A"]));
}

/// `keeps every board of 40 live 60-node DAGs apart`
#[test]
fn forty_boards_of_sixty_are_apart() {
    let (bus, _bridge, frames) = setup();
    for board in 0..40 {
        let names: Vec<String> = (0..60).map(|i| format!("b{board}-n{i}")).collect();
        let nodes: Vec<&str> = names.iter().map(String::as_str).collect();
        dag(
            &bus,
            &format!("ep-{board}"),
            &nodes,
            Some(&format!("profile-{board}")),
        );
    }
    frames.borrow_mut().clear();
    for board in 0..40 {
        narrative(&bus, &format!("b{board}-n0"), "x");
    }
    let expected: Vec<Option<String>> = (0..40).map(|b| Some(format!("profile-{b}"))).collect();
    assert_eq!(origins(&frames), expected);
}

/// `drops a whole least-recently-used board, never half of a live one`
#[test]
fn evicts_a_whole_board() {
    let (bus, _bridge, frames) = setup();
    for board in 0..=200 {
        dag(
            &bus,
            &format!("ep-{board}"),
            &[&format!("b{board}-n0"), &format!("b{board}-n1")],
            Some(&format!("profile-{board}")),
        );
    }
    frames.borrow_mut().clear();
    narrative(&bus, "b0-n0", "x");
    narrative(&bus, "b0-n1", "x");
    assert!(frames.borrow().is_empty());
    narrative(&bus, "b200-n0", "x");
    narrative(&bus, "b200-n1", "x");
    assert_eq!(origins(&frames), some(&["profile-200", "profile-200"]));
}

/// `a board larger than the node bound keeps its early nodes and fails closed on the rest`
#[test]
fn an_oversized_board_keeps_its_early_nodes() {
    let (bus, _bridge, frames) = setup();
    let names: Vec<String> = (0..10_001).map(|i| format!("n{i}")).collect();
    let nodes: Vec<&str> = names.iter().map(String::as_str).collect();
    dag(&bus, "ep-A", &nodes, Some("profile-A"));
    frames.borrow_mut().clear();
    narrative(&bus, "n0", "x");
    narrative(&bus, "n9999", "x");
    narrative(&bus, "n10000", "x");
    assert_eq!(origins(&frames), some(&["profile-A", "profile-A"]));
}

/// `a board still in use is not the one eviction picks`
#[test]
fn a_board_in_use_is_not_evicted() {
    let (bus, _bridge, frames) = setup();
    dag(&bus, "ep-old", &["old-n"], Some("profile-A"));
    for board in 0..199 {
        dag(&bus, &format!("ep-{board}"), &[], Some("profile-B"));
    }
    narrative(&bus, "old-n", "x");
    dag(&bus, "ep-new", &[], Some("profile-C"));
    frames.borrow_mut().clear();
    narrative(&bus, "old-n", "x");
    assert_eq!(origins(&frames), some(&["profile-A"]));
}

/// `broadcasts workspace:mode_suggest events`
#[test]
fn broadcasts_mode_suggest() {
    let (bus, _bridge, frames) = setup();
    mode_suggest(&bus);
    assert_eq!(frames.borrow().len(), 1);
    let frame = &parsed(&frames)[0];
    assert_eq!(frame["type"], "workspace:mode_suggest");
    assert_eq!(frame["payload"]["mode"], "monitor");
}

/// `broadcasts workspace:notification events`
#[test]
fn broadcasts_notifications() {
    let (bus, _bridge, frames) = setup();
    bus.emit(&WorkspaceEvent::WorkspaceNotification(
        WorkspaceNotification {
            title: "Alert".into(),
            message: "Something happened".into(),
            severity: Severity::Warning,
        },
    ));
    assert_eq!(frames.borrow().len(), 1);
    let frame = &parsed(&frames)[0];
    assert_eq!(frame["type"], "workspace:notification");
    assert_eq!(frame["payload"]["severity"], "warning");
}

/// `broadcasts monitor:dag_init events`
#[test]
fn broadcasts_dag_init() {
    let (bus, _bridge, frames) = setup();
    dag(&bus, "root-1", &["n1"], None);
    assert_eq!(frames.borrow().len(), 1);
    let frame = &parsed(&frames)[0];
    assert_eq!(frame["type"], "monitor:dag_init");
    assert_eq!(frame["payload"]["nodes"].as_array().unwrap().len(), 1);
}

/// `broadcasts monitor:gate_request events`
#[test]
fn broadcasts_gate_requests() {
    let (bus, _bridge, frames) = setup();
    dag(&bus, "root-1", &["node-1"], None);
    bus.emit(&WorkspaceEvent::MonitorGateRequest(MonitorGateRequest {
        root_id: "root-1".to_owned(),
        node_id: "node-1".to_owned(),
        gate_type: GateType::ReviewStuck,
        message: "Task stuck".into(),
    }));
    assert_eq!(frames.borrow().len(), 2);
    let frame = &parsed(&frames)[1];
    assert_eq!(frame["type"], "monitor:gate_request");
    assert_eq!(frame["payload"]["gateType"], "review_stuck");
}

/// `stop() prevents further broadcasting`
#[test]
fn stop_ends_broadcasting() {
    let (bus, bridge, frames) = setup();
    bridge.stop();
    update(&bus, "root-1", "node-1", "completed");
    assert!(frames.borrow().is_empty());
}

/// `stop() is idempotent — calling twice does not throw`
#[test]
fn stop_twice_is_fine() {
    let (_bus, bridge, _frames) = setup();
    bridge.stop();
    bridge.stop();
}

/// `broadcasts multiple events in sequence`
#[test]
fn broadcasts_in_sequence() {
    let (bus, _bridge, frames) = setup();
    dag(&bus, "root-1", &["node-1"], None);
    update(&bus, "root-1", "node-1", "executing");
    activity(&bus, Some("node-1"));
    bus.emit(&WorkspaceEvent::MonitorReviewResult(MonitorReviewResult {
        root_id: "root-1".to_owned(),
        node_id: "node-1".to_owned(),
        review_type: ReviewType::SpecReview,
        passed: true,
        issues: Vec::new(),
        iteration: 1.0,
        max_iterations: 3.0,
    }));
    assert_eq!(
        types(&frames),
        [
            "monitor:dag_init",
            "monitor:task_update",
            "monitor:agent_activity",
            "monitor:review_result"
        ]
    );
}
