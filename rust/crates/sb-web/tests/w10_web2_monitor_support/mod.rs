//! What the monitor tests share: a bus that keeps what it emitted, and goal trees.

pub mod http;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::core::event_bus::typed_event_bus;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree, ReviewStatus};
use sb_js::json;
use sb_rt::{BusListener, Event, Handled};
use sb_web::dashboard::workspace_event_json::payload_value;
use serde_json::Value;

pub type Calls = Rc<RefCell<Vec<(String, Value)>>>;

/// Every event the monitor lifecycle can emit, with its payload as the portal reads it.
pub fn recording_bus() -> (WorkspaceBus, Calls) {
    let bus: WorkspaceBus = typed_event_bus();
    let calls = Calls::default();
    let seen = calls.clone();
    let listener: BusListener<WorkspaceEvent> = Rc::new(move |event: &WorkspaceEvent| {
        let text = json::stringify(&payload_value(event)).unwrap();
        seen.borrow_mut().push((
            event.name().to_owned(),
            serde_json::from_str(&text).unwrap(),
        ));
        Handled::Done(Ok(()))
    });
    for name in [
        "monitor:dag_init",
        "monitor:task_update",
        "monitor:dag_restructure",
    ] {
        bus.on(name, &listener);
    }
    (bus, calls)
}

pub fn node(id: &str, parent: Option<&str>, task: &str, depth: f64, deps: &[&str]) -> GoalNode {
    GoalNode {
        id: id.to_owned(),
        parent_id: parent.map(str::to_owned),
        task: task.into(),
        depends_on: deps.iter().map(|d| (*d).to_owned()).collect(),
        depth,
        status: GoalStatus::Pending,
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

pub fn tree(nodes: Vec<GoalNode>, description: &str) -> GoalTree {
    let mut map = GoalNodes::new();
    for node in nodes {
        map.set(node.id.clone(), node);
    }
    GoalTree {
        root_id: "goal_root".to_owned(),
        session_id: "session-1".to_owned(),
        task_description: description.into(),
        nodes: map,
        created_at: 1.0,
        plan_summary: None,
    }
}

/// The root and one child.
pub fn small_tree() -> GoalTree {
    tree(
        vec![
            node("goal_root", None, "Root task", 0.0, &[]),
            node("goal_child_1", Some("goal_root"), "Child task", 1.0, &[]),
        ],
        "Test goal tree",
    )
}

/// The root and two children, the second after the first.
pub fn two_child_tree() -> GoalTree {
    let mut root = node("goal_root", None, "Root task", 0.0, &[]);
    root.status = GoalStatus::Executing;
    let mut a = node("goal_childA", Some("goal_root"), "Sub-task A", 1.0, &[]);
    let mut b = node(
        "goal_childB",
        Some("goal_root"),
        "Sub-task B",
        1.0,
        &["goal_childA"],
    );
    a.review_status = Some(ReviewStatus::None);
    b.review_status = Some(ReviewStatus::None);
    tree(vec![root, a, b], "Root task")
}

pub fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

pub fn is_id(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|uuid| {
        let parts: Vec<&str> = uuid.split('-').collect();
        parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12])
            && parts.concat().chars().all(|c| c.is_ascii_hexdigit())
    })
}
