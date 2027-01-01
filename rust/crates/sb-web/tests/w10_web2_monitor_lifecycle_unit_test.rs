//! `tests/unit/monitor-lifecycle.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]
#![allow(dead_code)]

mod w10_web2_monitor_support;

use sb_contracts::dashboard::workspace_events::{
    MonitorDag, WorkspaceEvent, goal_tree_to_dag_payload,
};
use sb_contracts::goals::types::GoalTree;
use sb_web::dashboard::monitor_lifecycle::MonitorLifecycle;
use sb_web::dashboard::workspace_event_json::payload_value;
use serde_json::{Value, json};
use w10_web2_monitor_support::*;

fn setup() -> (MonitorLifecycle, Calls) {
    let (bus, calls) = recording_bus();
    (MonitorLifecycle::new(bus), calls)
}

fn all(calls: &Calls) -> Vec<(String, Value)> {
    calls.borrow().clone()
}

fn of(calls: &Calls, name: &str) -> Vec<Value> {
    calls
        .borrow()
        .iter()
        .filter(|(event, _)| event == name)
        .map(|(_, payload)| payload.clone())
        .collect()
}

fn last(calls: &Calls) -> (String, Value) {
    calls.borrow().last().cloned().unwrap()
}

/// The episode root and the card of the `at`th emit.
fn ids(calls: &Calls, at: usize) -> (String, String) {
    let payload = &calls.borrow()[at].1;
    (
        text(&payload["rootId"]).to_owned(),
        text(&payload["nodes"][0]["id"]).to_owned(),
    )
}

/// `goalTreeToDagPayload(tree, scope)` as the portal reads it.
fn converted(goals: &GoalTree, scope: &str) -> Value {
    let dag = goal_tree_to_dag_payload(goals, Some(scope));
    let event = WorkspaceEvent::MonitorDagInit(MonitorDag {
        root_id: dag.root_id,
        nodes: dag.nodes,
        edges: dag.edges,
        conversation_id: dag.conversation_id,
    });
    serde_json::from_str(&sb_js::json::stringify(&payload_value(&event)).unwrap()).unwrap()
}

fn root(payload: &Value) -> String {
    text(&payload["rootId"]).to_owned()
}

/// `requestStart emits monitor:dag_init with a single node (status: executing, reviewStatus: none)`
#[test]
fn start_emits_one_card() {
    let (lc, calls) = setup();
    lc.request_start("conv-1", "Fix the login bug".into(), None);
    assert_eq!(of(&calls, "monitor:dag_init").len(), 1);
    let p = last(&calls).1;
    let node = &p["nodes"][0];
    assert_eq!(p["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(node["status"], "executing");
    assert_eq!(node["reviewStatus"], "none");
    assert_eq!(node["task"], "Fix the login bug");
    assert_eq!(node["depth"], 1);
    assert_eq!(node["dependsOn"], json!([]));
    assert!(text(&p["rootId"]).starts_with("ep-"));
    assert!(text(&node["id"]).starts_with("req-"));
    assert_ne!(p["rootId"], node["id"]);
    assert_eq!(p["edges"], json!([]));
}

/// `requestStart truncates messages longer than 200 chars`
#[test]
fn start_cuts_a_long_message() {
    let (lc, calls) = setup();
    lc.request_start("conv-1", "A".repeat(250).into(), None);
    let task = text(&last(&calls).1["nodes"][0]["task"]).to_owned();
    assert_eq!(sb_js::len16(&task), 201);
    assert!(task.ends_with('\u{2026}'));
    assert!(task.starts_with(&"A".repeat(200)));
}

/// W10-CMP1: half of a surrogate pair in a request stays what it is on its card.
#[test]
fn a_card_keeps_half_a_pair() {
    use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
    use sb_contracts::traits::MonitorSink;
    use sb_js::JsString;
    use sb_js::json::stringify;

    let bus: sb_contracts::dashboard::workspace_bus::WorkspaceBus =
        sb_contracts::core::event_bus::typed_event_bus();
    let shown = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let seen = shown.clone();
    let listener: sb_rt::BusListener<WorkspaceEvent> =
        std::rc::Rc::new(move |event: &WorkspaceEvent| {
            *seen.borrow_mut() = stringify(&payload_value(event)).unwrap();
            sb_rt::Handled::Done(Ok(()))
        });
    bus.on("monitor:dag_init", &listener);
    let lc = MonitorLifecycle::new(bus);
    let sink: &dyn MonitorSink = &lc;
    let asked = JsString::from_units(vec![0x61, 0xd83d, 0x62]);
    sink.request_start("conv-1".to_owned(), asked, None)
        .unwrap();
    assert!(
        shown.borrow().contains(r#""task":"a\ud83db""#),
        "{}",
        shown.borrow()
    );
}

/// `goalDecomposed emits monitor:dag_init with the full goal tree payload`
#[test]
fn decomposed_emits_the_full_tree() {
    let (lc, calls) = setup();
    let goals = two_child_tree();
    lc.request_start("conv-1", "some task".into(), None);
    let episode = ids(&calls, 0).0;
    calls.borrow_mut().clear();
    lc.goal_decomposed("conv-1", &goals, None);
    let inits = of(&calls, "monitor:dag_init");
    assert_eq!(inits.len(), 1);
    let mut expected = converted(&goals, "conv-1");
    expected["rootId"] = json!(episode);
    assert_eq!(inits[0], expected);
    assert_eq!(inits[0]["nodes"].as_array().unwrap().len(), 2);
    assert_ne!(inits[0]["rootId"], "goal_root");
}

/// `goalDecomposed settles the simple task then clears tracking so requestEnd is a no-op`
#[test]
fn decomposed_leaves_one_settle() {
    let (lc, calls) = setup();
    lc.request_start("conv-1", "some task".into(), None);
    lc.goal_decomposed("conv-1", &two_child_tree(), None);
    lc.request_end("conv-1", false, None);
    let updates = of(&calls, "monitor:task_update");
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["status"], "completed");
}

/// `requestEnd emits monitor:task_update with status: completed when no decomposition happened`
#[test]
fn end_without_decomposition_completes_the_card() {
    let (lc, calls) = setup();
    lc.request_start("conv-1", "simple task".into(), None);
    lc.request_end("conv-1", false, None);
    let (episode, card) = ids(&calls, 0);
    let updates = of(&calls, "monitor:task_update");
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["status"], "completed");
    assert_eq!(updates[0]["rootId"], episode);
    assert_eq!(updates[0]["nodeId"], card);
    assert_ne!(episode, card);
}

/// `requestEnd emits status: failed when failed=true`
#[test]
fn end_failed_fails_the_card() {
    let (lc, calls) = setup();
    lc.request_start("conv-1", "failing task".into(), None);
    lc.request_end("conv-1", true, None);
    let updates = of(&calls, "monitor:task_update");
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["status"], "failed");
}

/// `requestEnd is a no-op after goalDecomposed was called`
#[test]
fn end_after_decomposed_emits_nothing() {
    let (lc, calls) = setup();
    lc.request_start("conv-1", "task".into(), None);
    lc.goal_decomposed("conv-1", &two_child_tree(), None);
    calls.borrow_mut().clear();
    lc.request_end("conv-1", false, None);
    assert!(all(&calls).is_empty());
}

/// `requestEnd is a no-op if requestStart was never called`
#[test]
fn end_of_an_unstarted_scope_emits_nothing() {
    let (lc, calls) = setup();
    lc.request_end("conv-never-started", false, None);
    assert!(all(&calls).is_empty());
}

/// `goalRestructured emits monitor:dag_restructure with the goal tree payload`
#[test]
fn restructured_emits_the_converted_tree() {
    let (lc, calls) = setup();
    let goals = two_child_tree();
    lc.goal_restructured("conv-1", &goals, None);
    assert_eq!(
        of(&calls, "monitor:dag_restructure"),
        vec![converted(&goals, "conv-1")]
    );
}

/// `multiple conversation scopes are tracked independently`
#[test]
fn conversation_scopes_are_apart() {
    let (lc, calls) = setup();
    lc.request_start("conv-A", "Task A".into(), None);
    lc.request_start("conv-B", "Task B".into(), None);
    assert_eq!(of(&calls, "monitor:dag_init").len(), 2);
    lc.goal_decomposed("conv-A", &two_child_tree(), None);
    lc.request_end("conv-A", false, None);
    lc.request_end("conv-B", false, None);
    let updates = of(&calls, "monitor:task_update");
    assert_eq!(updates.len(), 2);
    assert!(updates.iter().all(|u| u["status"] == "completed"));
}

/// `continues the same episode for an in-progress follow-up, then opens a new episode after terminal`
#[test]
fn an_episode_continues_then_rolls_over() {
    let (lc, calls) = setup();
    lc.request_start("conv-1", "first".into(), None);
    lc.request_start("conv-1", "second".into(), None);
    let (one, two) = (ids(&calls, 0), ids(&calls, 1));
    assert_eq!(two.0, one.0);
    assert_ne!(two.1, one.1);
    lc.request_end("conv-1", false, None);
    lc.request_start("conv-1", "third".into(), None);
    let third = root(&last(&calls).1);
    assert_ne!(third, one.0);
    assert!(third.starts_with("ep-"));
}

/// `keeps the conversationId (chat-scope) stable across an episode rollover so identity/memory is never fragmented`
#[test]
fn the_conversation_id_is_stable() {
    let (lc, calls) = setup();
    lc.request_start("conv-1", "first".into(), None);
    lc.request_end("conv-1", false, None);
    lc.request_start("conv-1", "second".into(), None);
    let inits = of(&calls, "monitor:dag_init");
    assert_ne!(inits[0]["rootId"], inits[1]["rootId"]);
    assert_eq!(inits[0]["conversationId"], "conv-1");
    assert_eq!(inits[1]["conversationId"], "conv-1");
}
