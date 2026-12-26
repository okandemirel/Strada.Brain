//! The monitor frames kept per DAG root and replayed to a socket that joins late.

use sb_contracts::channels::web::instance_access::InstanceFacts;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};

use super::super::transport::ws::WsSocket;
use super::super::ws_protocol::{DagTopology, merge_dag_topology, spread_object};
use super::{WebChannel, stringify};

/// The cached frames of one root; index 0 is the dag frame.
pub(super) type Frames = Vec<String>;

const MAX_MONITOR_SNAPSHOT_MESSAGES: usize = 200;
const DEFAULT_MONITOR_ROOT: &str = "__default__";

const CACHEABLE_MONITOR_TYPES: [&str; 15] = [
    "monitor:task_update",
    "monitor:substep",
    "monitor:agent_activity",
    "progress:narrative",
    "supervisor:activated",
    "supervisor:plan_ready",
    "supervisor:wave_start",
    "supervisor:node_start",
    "supervisor:node_complete",
    "supervisor:complete",
    // Terminal and negative frames: a replayed board is never greener than the live one.
    "supervisor:node_failed",
    "supervisor:wave_done",
    "supervisor:verify_start",
    "supervisor:verify_done",
    "supervisor:aborted",
];

// Held for the owner's decision (W10-14): forwarded, never sent.
const UNSENT_CACHEABLE_TYPES: [&str; 2] = ["monitor:review_result", "supervisor:escalation"];
// End of the W10-14 block.

fn text_of<'a>(value: &'a Value, key: &str) -> Option<&'a JsString> {
    value.get(key).and_then(Value::as_str)
}

/// The topology a cached dag frame carries, when it is well-formed.
fn dag_topology_of(payload: Option<&Value>) -> Option<DagTopology> {
    let payload = payload?;
    let Some(Value::Array(nodes)) = payload.get("nodes") else {
        return None;
    };
    let edges = match payload.get("edges") {
        None => Vec::new(),
        Some(Value::Array(edges)) => edges.clone(),
        Some(_) => return None,
    };
    let node_ok = |node: &Value| text_of(node, "id").is_some();
    let edge_ok =
        |edge: &Value| text_of(edge, "source").is_some() && text_of(edge, "target").is_some();
    (nodes.iter().all(node_ok) && edges.iter().all(edge_ok)).then(|| DagTopology {
        nodes: nodes.clone(),
        edges,
    })
}

/// The cached dag frame with a new `dag_init`'s nodes and edges added; `None` when the two
/// cannot be folded.
fn fold_dag_init_frame(previous: Option<&String>, next: &Value) -> Option<String> {
    let prev = json::parse(previous?).ok()?;
    let prev_type = text_of(&prev, "type")?;
    if *prev_type != *"monitor:dag_init" && *prev_type != *"monitor:dag_restructure" {
        return None;
    }
    // `prev.origin !== next.origin`: two objects are never the same one.
    let same_origin = match (prev.get("origin"), next.get("origin")) {
        (None, None) => true,
        (Some(Value::Object(_) | Value::Array(_)), _) => false,
        (a, b) => a == b,
    };
    if !same_origin {
        return None;
    }
    let prev_topology = dag_topology_of(prev.get("payload"))?;
    let next_topology = dag_topology_of(next.get("payload"))?;
    let merged = merge_dag_topology(&prev_topology, &next_topology);

    let mut payload: Object = spread_object(prev.get("payload")?);
    for (key, value) in spread_object(next.get("payload")?).iter() {
        payload.insert(key.clone(), value.clone());
    }
    payload.insert("nodes", Value::Array(merged.nodes));
    payload.insert("edges", Value::Array(merged.edges));
    let mut frame = spread_object(next);
    frame.insert("payload", Value::Object(payload));
    Some(stringify(&Value::Object(frame)))
}

/// The `origin` stamped on a frame.
fn frame_origin(message: &str) -> Option<JsString> {
    let parsed = json::parse(message).ok()?;
    text_of(&parsed, "origin").cloned()
}

impl WebChannel {
    /// The list an incremental frame belongs to: its own root's, else the most recently opened
    /// one, else a fresh default.
    fn with_incremental_root(&self, root_id: Option<&JsString>, apply: impl FnOnce(&mut Frames)) {
        let mut snapshots = self.0.monitor_snapshots.borrow_mut();
        let mut last = self.0.last_monitor_root.borrow_mut();
        let own = root_id.filter(|id| !id.is_empty()).and_then(|id| {
            snapshots
                .get(id)
                .cloned()
                .map(|frames| (id.clone(), frames))
        });
        let found = own.or_else(|| {
            let key = last.clone().filter(|key| !key.is_empty())?;
            snapshots.get(&key).cloned().map(|frames| (key, frames))
        });
        let (key, mut frames) = found.unwrap_or_else(|| {
            let key = JsString::from(DEFAULT_MONITOR_ROOT);
            *last = Some(key.clone());
            (key, Vec::new())
        });
        apply(&mut frames);
        snapshots.set(key, frames);
    }

    /// Keeps a broadcast frame for replay and returns the origin it is stamped with.
    pub(super) fn cache_monitor_frame(&self, message: &str) -> Option<JsString> {
        // Not JSON: nothing is cached.
        let parsed = json::parse(message).ok()?;
        let origin = text_of(&parsed, "origin").cloned();
        let kind = text_of(&parsed, "type");
        let root_id = parsed.get("payload").and_then(|p| text_of(p, "rootId"));
        let is = |name: &str| kind.is_some_and(|kind| *kind == *name);
        if is("monitor:dag_init") || is("monitor:dag_restructure") {
            // A restructure resets this root's board; a dag_init adds to it.
            let key = root_id
                .cloned()
                .unwrap_or_else(|| JsString::from(DEFAULT_MONITOR_ROOT));
            let mut snapshots = self.0.monitor_snapshots.borrow_mut();
            let cached = snapshots.get(&key).cloned();
            let folded = cached
                .as_ref()
                .filter(|_| is("monitor:dag_init"))
                .and_then(|frames| fold_dag_init_frame(frames.first(), &parsed));
            let frames = match (cached, folded) {
                (Some(mut frames), Some(folded)) => {
                    if let Some(first) = frames.first_mut() {
                        *first = folded;
                    }
                    frames
                }
                _ => vec![message.to_owned()],
            };
            snapshots.set(key.clone(), frames);
            *self.0.last_monitor_root.borrow_mut() = Some(key);
        } else if CACHEABLE_MONITOR_TYPES
            .iter()
            .chain(UNSENT_CACHEABLE_TYPES.iter())
            .any(|name| is(name))
        {
            self.with_incremental_root(root_id, |target| {
                // Index 0 is the dag frame: the oldest incremental goes.
                if target.len() >= MAX_MONITOR_SNAPSHOT_MESSAGES {
                    target.remove(1);
                }
                target.push(message.to_owned());
            });
        }
        origin
    }

    /// Whether a frame stamped with `origin` may reach the client of `profile_id`.
    pub(super) fn monitor_frame_visible_to(
        &self,
        origin: Option<&JsString>,
        profile_id: &str,
        facts: Option<&InstanceFacts>,
    ) -> bool {
        let Some(origin) = origin else { return true };
        if *origin == *profile_id {
            return true;
        }
        // A lone surrogate is in no issued id.
        let origin = origin.to_string_lossy();
        self.origin_visible_to(&origin, profile_id, facts)
    }

    pub(super) fn replay_monitor_state(&self, ws: &WsSocket, profile_id: &str) {
        let facts = self.instance_facts();
        let boards: Vec<Frames> = self
            .0
            .monitor_snapshots
            .borrow()
            .values()
            .cloned()
            .collect();
        for message in boards.iter().flatten() {
            if !ws.is_open() {
                return;
            }
            let origin = frame_origin(message);
            if !self.monitor_frame_visible_to(origin.as_ref(), profile_id, Some(&facts)) {
                continue;
            }
            ws.send(message);
        }
    }
}
