//! `dashboard/monitor-bridge.ts`: the workspace bus forwarded to the WebSocket clients, each
//! frame stamped with its origin (the conversation scope it was emitted under).
//!
//! Most frames name their scope as `conversationId`; those that grow a board carry only
//! `rootId`, so a root's owner is learned from the first frame that names both. A
//! conversation-scoped frame that names a board nothing ever declared goes to nobody.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_js::json::{self, Object, Value};
use sb_log::{Meta, get_logger_safe};
use sb_rt::{BusListener, Handled, Thrown};

use super::workspace_event_json::payload_value;

/// Bound on remembered boards (root to origin).
const MAX_TRACKED_ROOTS: usize = 200;

/// Bound on remembered node and board pairs, across all boards. Boards are evicted whole.
const MAX_TRACKED_NODES: usize = 10_000;

/// The origin of a frame that belongs to no conversation scope.
const GLOBAL_ORIGIN: &str = "\u{0}global";

/// Frames that belong to ONE conversation by construction.
const CONVERSATION_SCOPED_EVENTS: [&str; 7] = [
    "monitor:dag_init",
    "monitor:dag_restructure",
    "monitor:task_update",
    "monitor:agent_activity",
    "monitor:gate_request",
    "monitor:substep",
    "progress:narrative",
];

/// Events that DECLARE a board: they carry its full node list.
const BOARD_DECLARING_EVENTS: [&str; 2] = ["monitor:dag_init", "monitor:dag_restructure"];

/// The workspace events forwarded to connected clients.
const FORWARDED_EVENTS: [&str; 24] = [
    "monitor:dag_init",
    "monitor:task_update",
    "monitor:agent_activity",
    "monitor:gate_request",
    "monitor:dag_restructure",
    "monitor:substep",
    "progress:narrative",
    "canvas:agent_draw",
    "canvas:shapes_add",
    "code:file_open",
    "code:file_update",
    "code:terminal_output",
    "workspace:mode_suggest",
    "workspace:notification",
    "supervisor:activated",
    "supervisor:plan_ready",
    "supervisor:wave_start",
    "supervisor:node_start",
    "supervisor:node_complete",
    "supervisor:node_failed",
    "supervisor:wave_done",
    "supervisor:verify_start",
    "supervisor:verify_done",
    "supervisor:complete",
];

/// Also forwarded.
const FORWARDED_BUDGET_EVENTS: [&str; 3] =
    ["supervisor:aborted", "budget:warning", "budget:exceeded"];

// ── Owner list W10-14: events forwarded that nothing sends ─────────────────────────────
const UNSENT_CONVERSATION_SCOPED_EVENT: &str = "monitor:review_result";
const UNSENT_FORWARDED_EVENTS: [&str; 9] = [
    UNSENT_CONVERSATION_SCOPED_EVENT,
    "canvas:shapes_update",
    "canvas:shapes_remove",
    "canvas:viewport",
    "canvas:arrange",
    "code:terminal_clear",
    "code:annotation_add",
    "code:annotation_clear",
    "supervisor:escalation",
];
// ───────────────────────────────────────────────────────────────────────────────────────

fn is_conversation_scoped(event: &str) -> bool {
    CONVERSATION_SCOPED_EVENTS.contains(&event) || event == UNSENT_CONVERSATION_SCOPED_EVENT
}

/// A string member of a payload, when it is not empty.
fn read_string(payload: &Value, key: &str) -> Option<String> {
    let value = payload.get(key)?.as_str()?;
    (!value.is_empty()).then(|| value.to_string_lossy())
}

/// The node ids a DAG payload declares, at the top level or under `dag`.
fn read_node_ids(payload: &Value) -> Vec<String> {
    let lists = [
        payload.get("nodes"),
        payload.get("dag").and_then(|dag| dag.get("nodes")),
    ];
    lists
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|node| read_string(node, "id"))
        .collect()
}

struct Board {
    origin: String,
    nodes: HashSet<String>,
}

/// Ownership is held per board: a root, its origin and the node ids that belong to it.
#[derive(Default)]
struct Boards {
    /// rootId (or a synthetic key for a scope with no root) to its board, least recent first.
    boards: LinkedHashMap<String, Board>,
    /// nodeId to the board key that declared it.
    node_boards: std::collections::HashMap<String, String>,
    tracked_nodes: usize,
}

impl Boards {
    fn forget_board(&mut self, key: &str) {
        let Some(board) = self.boards.remove(key) else {
            return;
        };
        for node in &board.nodes {
            if self.node_boards.get(node).is_some_and(|owner| owner == key) {
                self.node_boards.remove(node);
            }
        }
        self.tracked_nodes -= board.nodes.len();
    }

    fn oldest(&self) -> Option<String> {
        self.boards.front().map(|(key, _)| key.clone())
    }

    /// The board of `key`, created or re-originated, and made the most recent.
    fn touch_board(&mut self, key: &str, origin: &str) {
        if let Some(mut existing) = self.boards.remove(key) {
            existing.origin = origin.to_owned();
            self.boards.insert(key.to_owned(), existing);
            return;
        }
        while self.boards.len() >= MAX_TRACKED_ROOTS {
            let Some(oldest) = self.oldest() else { break };
            self.forget_board(&oldest);
        }
        self.boards.insert(
            key.to_owned(),
            Board {
                origin: origin.to_owned(),
                nodes: HashSet::new(),
            },
        );
    }

    /// `node_id` belongs to `key`'s board. The bound evicts OTHER boards, oldest first.
    fn remember_node(&mut self, key: &str, node_id: &str) {
        let owner = self.node_boards.get(node_id).cloned();
        if owner.as_deref() == Some(key) {
            return;
        }
        if let Some(owner) = owner
            && let Some(previous) = self.boards.get_mut(&owner)
            && previous.nodes.remove(node_id)
        {
            self.tracked_nodes -= 1;
        }
        while self.tracked_nodes >= MAX_TRACKED_NODES {
            let Some(oldest) = self.oldest().filter(|oldest| oldest != key) else {
                break;
            };
            self.forget_board(&oldest);
        }
        // One board larger than the whole bound: stop remembering.
        if self.tracked_nodes >= MAX_TRACKED_NODES {
            return;
        }
        let Some(board) = self.boards.get_mut(key) else {
            return;
        };
        board.nodes.insert(node_id.to_owned());
        self.node_boards.insert(node_id.to_owned(), key.to_owned());
        self.tracked_nodes += 1;
    }

    /// Everything a frame declares about its board, under `origin`.
    fn learn(
        &mut self,
        payload: &Value,
        origin: &str,
        root_id: Option<&str>,
        node_id: Option<&str>,
    ) {
        let key = root_id.map_or_else(|| format!("\u{0}scope:{origin}"), str::to_owned);
        self.touch_board(&key, origin);
        if let Some(node_id) = node_id {
            self.remember_node(&key, node_id);
        }
        for id in read_node_ids(payload) {
            self.remember_node(&key, &id);
        }
    }

    /// The remembered board of a frame, which this use makes the most recent.
    fn recall(&mut self, root_id: Option<&str>, node_id: Option<&str>) -> Option<(String, String)> {
        let key = match root_id {
            Some(root) => root.to_owned(),
            None => self.node_boards.get(node_id?)?.clone(),
        };
        let board = self.boards.remove(&key)?;
        let origin = board.origin.clone();
        self.boards.insert(key.clone(), board);
        Some((key, origin))
    }

    /// The origin of a frame: a conversation scope, `GLOBAL_ORIGIN`, or nothing when it names
    /// a board nothing ever declared.
    fn origin_of(&mut self, event: &str, payload: &Value) -> Option<String> {
        let conversation_id = read_string(payload, "conversationId");
        let root_id = read_string(payload, "rootId");
        let node_id = read_string(payload, "nodeId");
        let (root_id, node_id) = (root_id.as_deref(), node_id.as_deref());
        if let Some(conversation_id) = conversation_id {
            self.learn(payload, &conversation_id, root_id, node_id);
            return Some(conversation_id);
        }
        // A board declaration with no scope of its own is everybody's.
        if BOARD_DECLARING_EVENTS.contains(&event)
            && let Some(root) = root_id
        {
            let origin = self
                .boards
                .get(root)
                .map_or_else(|| GLOBAL_ORIGIN.to_owned(), |b| b.origin.clone());
            self.learn(payload, &origin, root_id, node_id);
            return Some(origin);
        }
        if let Some((key, origin)) = self.recall(root_id, node_id) {
            // An incremental still teaches about the nodes it names.
            if let Some(node_id) = node_id {
                self.remember_node(&key, node_id);
            }
            for id in read_node_ids(payload) {
                self.remember_node(&key, &id);
            }
            return Some(origin);
        }
        (root_id.is_none() && node_id.is_none()).then(|| GLOBAL_ORIGIN.to_owned())
    }
}

/// What sends a frame; an `Err` is what it threw, which the bus logs.
pub type Broadcast = Rc<dyn Fn(String) -> Result<(), Thrown>>;

fn forward(
    boards: &RefCell<Boards>,
    broadcast: &Broadcast,
    event: &WorkspaceEvent,
) -> Result<(), Thrown> {
    let name = sb_rt::Event::name(event);
    let payload = payload_value(event);
    let origin = boards.borrow_mut().origin_of(name, &payload);
    if origin.is_none() && is_conversation_scoped(name) {
        let mut meta = Meta::new();
        meta.insert("event", Value::from(name));
        for key in ["rootId", "nodeId"] {
            if let Some(value) = read_string(&payload, key) {
                meta.insert(key, Value::from(value));
            }
        }
        let _ =
            get_logger_safe().debug("monitor frame withheld: no attributable origin", Some(meta));
        return Ok(());
    }
    let mut frame = Object::new();
    frame.insert("type", name);
    frame.insert("payload", payload);
    if let Some(origin) = origin.filter(|o| !o.is_empty() && o != GLOBAL_ORIGIN) {
        frame.insert("origin", origin);
    }
    frame.insert("timestamp", Value::Number(sb_rt::date_now()));
    let text = json::stringify(&Value::Object(frame)).map_err(|e| Thrown(e.to_string()))?;
    broadcast(text)
}

/// `createMonitorBridge(workspaceBus, broadcast)`.
pub struct MonitorBridge {
    bus: WorkspaceBus,
    broadcast: Broadcast,
    boards: Rc<RefCell<Boards>>,
    listeners: RefCell<Vec<(&'static str, BusListener<WorkspaceEvent>)>>,
}

impl MonitorBridge {
    pub fn new(workspace_bus: WorkspaceBus, broadcast: Broadcast) -> Self {
        Self {
            bus: workspace_bus,
            broadcast,
            boards: Rc::default(),
            listeners: RefCell::default(),
        }
    }

    pub fn start(&self) {
        let events = FORWARDED_EVENTS
            .into_iter()
            .chain(FORWARDED_BUDGET_EVENTS)
            .chain(UNSENT_FORWARDED_EVENTS);
        for name in events {
            let (boards, broadcast) = (self.boards.clone(), self.broadcast.clone());
            let listener: BusListener<WorkspaceEvent> = Rc::new(move |event: &WorkspaceEvent| {
                Handled::Done(forward(&boards, &broadcast, event))
            });
            self.bus.on(name, &listener);
            self.listeners.borrow_mut().push((name, listener));
        }
    }

    pub fn stop(&self) {
        for (name, listener) in self.listeners.take() {
            self.bus.off(name, &listener);
        }
        *self.boards.borrow_mut() = Boards::default();
    }
}
