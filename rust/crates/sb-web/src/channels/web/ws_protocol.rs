//! `channels/web/ws-protocol.ts`: the wire contract of the web channel and the portal.

use std::collections::{HashMap, HashSet};

use sb_js::JsString;
use sb_js::json::{Object, Value};

/// Path the portal opens its chat socket on.
pub const WS_CHAT_PATH: &str = "/ws";

/// Close code for a socket whose chat was reclaimed by another socket.
pub const WS_CLOSE_SESSION_TAKEN: u16 = 4001;
pub const WS_CLOSE_SESSION_TAKEN_REASON: &str = "session_taken";

/// Close code the server uses for a rate-limited (policy-violating) socket.
pub const WS_CLOSE_POLICY_VIOLATION: u16 = 1008;

const MIB: u64 = 1024 * 1024;

/// Largest frame the server accepts; a bigger one closes the socket with 1009.
pub const WS_MAX_PAYLOAD_BYTES: u64 = 25 * MIB;

const CHAT_FRAME_RESERVE_BYTES: u64 = MIB;

/// Raw bytes all attachments of one message may add up to.
pub const MAX_ATTACHMENT_BYTES_PER_MESSAGE: u64 =
    ((WS_MAX_PAYLOAD_BYTES - CHAT_FRAME_RESERVE_BYTES) / 4) * 3;

pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 5;

/// The per-type caps of the server's media gate.
pub mod media_size_limits {
    pub const IMAGE: u64 = 20 * super::MIB;
    pub const VIDEO: u64 = 50 * super::MIB;
    pub const AUDIO: u64 = 25 * super::MIB;
    pub const DOCUMENT: u64 = 10 * super::MIB;
}

/// The largest single attachment of this MIME type the web chat can deliver.
pub fn max_attachment_bytes(mime_type: &str) -> u64 {
    let cap = if mime_type.starts_with("image/") {
        media_size_limits::IMAGE
    } else if mime_type.starts_with("video/") {
        media_size_limits::VIDEO
    } else if mime_type.starts_with("audio/") {
        media_size_limits::AUDIO
    } else {
        media_size_limits::DOCUMENT
    };
    cap.min(MAX_ATTACHMENT_BYTES_PER_MESSAGE)
}

/// What a `stream_update` frame carries: text to append, or text to replace what is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamUpdatePayload {
    Delta(JsString),
    Text(JsString),
}

/// What the server sends for `accumulated`, given the text the client has; `None` when nothing
/// changed.
pub fn next_stream_update(
    sent: Option<&JsString>,
    accumulated: &JsString,
) -> Option<StreamUpdatePayload> {
    match sent {
        Some(sent) if accumulated.units().starts_with(sent.units()) => {
            let delta = accumulated.slice(sent.len() as i64, None);
            (!delta.is_empty()).then_some(StreamUpdatePayload::Delta(delta))
        }
        _ => Some(StreamUpdatePayload::Text(accumulated.clone())),
    }
}

/// A monitor board's topology. The nodes and edges are objects whose `id`, `source` and
/// `target` are text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DagTopology {
    pub nodes: Vec<Value>,
    pub edges: Vec<Value>,
}

fn text_of<'a>(value: &'a Value, key: &str) -> Option<&'a JsString> {
    value.get(key).and_then(Value::as_str)
}

/// `monitor:dag_init` adds to a board: nodes are matched by id (the newer fields win) and edges
/// are deduplicated.
pub fn merge_dag_topology(prev: &DagTopology, next: &DagTopology) -> DagTopology {
    let mut nodes = prev.nodes.clone();
    let mut index_by_id: HashMap<JsString, usize> = HashMap::new();
    for (index, node) in nodes.iter().enumerate() {
        if let Some(id) = text_of(node, "id") {
            index_by_id.insert(id.clone(), index);
        }
    }
    for node in &next.nodes {
        let Some(id) = text_of(node, "id") else {
            continue;
        };
        match index_by_id.get(id).and_then(|at| nodes.get_mut(*at)) {
            Some(old) => *old = spread(old, node),
            None => {
                index_by_id.insert(id.clone(), nodes.len());
                nodes.push(node.clone());
            }
        }
    }
    let edge_key = |edge: &Value| {
        let mut key = text_of(edge, "source").cloned().unwrap_or_default();
        key.push_str("\u{0}");
        if let Some(target) = text_of(edge, "target") {
            key.push(target);
        }
        key
    };
    let mut seen: HashSet<JsString> = prev.edges.iter().map(edge_key).collect();
    let mut edges = prev.edges.clone();
    for edge in &next.edges {
        if seen.insert(edge_key(edge)) {
            edges.push(edge.clone());
        }
    }
    DagTopology { nodes, edges }
}

/// `{ ...a, ...b }` of two objects.
pub(crate) fn spread(a: &Value, b: &Value) -> Value {
    let mut out = spread_object(a);
    for (key, value) in spread_object(b).iter() {
        out.insert(key.clone(), value.clone());
    }
    Value::Object(out)
}

/// What a spread takes from a value: the members of an object, the items of an array and the
/// units of a string under their indices, nothing of anything else.
pub(crate) fn spread_object(value: &Value) -> Object {
    let mut out = Object::new();
    match value {
        Value::Object(object) => out = object.clone(),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                out.insert(index.to_string(), item.clone());
            }
        }
        Value::String(text) => {
            for (index, unit) in text.units().iter().enumerate() {
                let one = JsString::from_units(vec![*unit]);
                out.insert(index.to_string(), Value::String(one));
            }
        }
        _ => {}
    }
    out
}

/// The text a client shows after applying a `stream_update` frame to `current`.
pub fn apply_stream_update(current: &JsString, frame: &Value) -> JsString {
    if let Some(text) = text_of(frame, "text") {
        return text.clone();
    }
    let mut out = current.clone();
    if let Some(delta) = text_of(frame, "delta") {
        out.push(delta);
    }
    out
}
