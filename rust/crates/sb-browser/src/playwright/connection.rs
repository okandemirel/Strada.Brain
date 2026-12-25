//! `Connection` of the JS client: calls to the driver, and its objects as they are made, moved
//! and disposed of. Everything is on the runtime's thread, one message at a time.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use sb_contracts::AppError;
use sb_js::json::{Object, Value};
use sb_rt::{Task, start};
use tokio::sync::mpsc::UnboundedSender;

use super::protocol::{call_error, object, text_at};
use super::state::State;
use crate::agents::tools::browser_automation::Reply;

pub(super) const TARGET_CLOSED: &str = "Target page, context or browser has been closed";

/// What a call threw, and whether it was a `TargetClosedError`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct CallError {
    pub(super) error: AppError,
    pub(super) target_closed: bool,
}

impl CallError {
    pub(super) fn target_closed(api: &str) -> Self {
        Self {
            error: AppError::new(prefixed(api, TARGET_CLOSED)),
            target_closed: true,
        }
    }
}

impl From<CallError> for AppError {
    fn from(error: CallError) -> Self {
        error.error
    }
}

/// `<apiName>: <message>`.
pub(super) fn prefixed(api: &str, message: &str) -> String {
    format!("{api}: {message}")
}

pub(super) type Answer = Task<Result<Value, CallError>>;

/// An object the driver made.
pub(super) struct Node {
    pub(super) guid: String,
    pub(super) initializer: Value,
    pub(super) state: State,
    parent: RefCell<String>,
    children: RefCell<BTreeSet<String>>,
    collected: Cell<bool>,
}

struct Pending {
    api: &'static str,
    answer: Answer,
}

pub(super) struct Connection {
    this: Weak<Connection>,
    /// Goes when the connection closes, and with it the driver's standard input.
    outgoing: RefCell<Option<UnboundedSender<String>>>,
    last_id: Cell<u64>,
    pending: RefCell<HashMap<String, Pending>>,
    objects: RefCell<HashMap<String, Rc<Node>>>,
}

impl Connection {
    pub(super) fn new(outgoing: UnboundedSender<String>) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            this: this.clone(),
            outgoing: RefCell::new(Some(outgoing)),
            last_id: Cell::new(0),
            pending: RefCell::default(),
            objects: RefCell::default(),
        })
    }

    pub(super) fn is_closed(&self) -> bool {
        self.outgoing.borrow().is_none()
    }

    pub(super) fn node(&self, guid: &str) -> Option<Rc<Node>> {
        self.objects.borrow().get(guid).cloned()
    }

    /// The object a channel (`{ guid }`) under `name` stands for.
    pub(super) fn channel(&self, holder: &Value, name: &str) -> Option<Rc<Node>> {
        self.node(&text_at(holder.get(name)?, "guid")?)
    }

    /// `channel.<method>(params)`. An `undefined` param is left out.
    pub(super) fn call(
        &self,
        node: &Node,
        api: &'static str,
        method: &str,
        params: Object,
    ) -> Answer {
        self.timed_call(node, api, method, params, Value::Undefined)
    }

    /// [`Connection::call`] with the `timeout` the driver holds the call to.
    pub(super) fn timed_call(
        &self,
        node: &Node,
        api: &'static str,
        method: &str,
        params: Object,
        timeout: Value,
    ) -> Answer {
        if node.collected.get() && !self.is_closed() {
            let message = "The object has been collected to prevent unbounded heap growth.";
            return settled(Err(CallError {
                error: AppError::new(prefixed(api, message)),
                target_closed: false,
            }));
        }
        self.send(&node.guid, api, method, params, timeout)
    }

    pub(super) fn send(
        &self,
        guid: &str,
        api: &'static str,
        method: &str,
        params: Object,
        timeout: Value,
    ) -> Answer {
        let id = format!("call@{}", self.last_id.get() + 1);
        self.last_id.set(self.last_id.get() + 1);
        let message = object([
            ("id", id.as_str().into()),
            ("guid", guid.into()),
            ("method", method.into()),
            ("params", params.into()),
            ("metadata", object([("timeout", timeout)]).into()),
        ]);
        let text = match sb_js::json::stringify(&message.into()) {
            Ok(text) => text,
            Err(e) => {
                return settled(Err(CallError {
                    error: AppError::new(prefixed(api, &e.to_string())),
                    target_closed: false,
                }));
            }
        };
        let sent = self
            .outgoing
            .borrow()
            .as_ref()
            .is_some_and(|outgoing| outgoing.send(text).is_ok());
        if !sent {
            return settled(Err(CallError::target_closed(api)));
        }
        let answer = Task::pending();
        let pending = Pending {
            api,
            answer: answer.clone(),
        };
        self.pending.borrow_mut().insert(id, pending);
        answer
    }

    /// `dispatch`.
    pub(super) fn receive(&self, message: &Value) {
        if let Some(id) = text_at(message, "id") {
            let pending = self.pending.borrow_mut().remove(&id);
            if let Some(Pending { api, answer }) = pending {
                answer.settle(match (message.get("result"), message.get("error")) {
                    (None, Some(error)) => Err(call_error(api, error, message.get("log"))),
                    (result, _) => Ok(result.cloned().unwrap_or(Value::Undefined)),
                });
            }
            return;
        }
        let guid = text_at(message, "guid").unwrap_or_default();
        let method = text_at(message, "method").unwrap_or_default();
        let params = message.get("params").cloned().unwrap_or(Value::Undefined);
        match method.as_str() {
            "__create__" => self.create(&guid, &params),
            "__adopt__" => self.adopt(&guid, &text_at(&params, "guid").unwrap_or_default()),
            "__dispose__" => {
                self.dispose(&guid, text_at(&params, "reason").as_deref() == Some("gc"))
            }
            event => {
                if let (Some(node), Some(this)) = (self.node(&guid), self.this.upgrade()) {
                    node.state.on_event(&this, event, &params);
                }
            }
        }
    }

    fn create(&self, parent: &str, params: &Value) {
        let guid = text_at(params, "guid").unwrap_or_default();
        let kind = text_at(params, "type").unwrap_or_default();
        let initializer = params
            .get("initializer")
            .cloned()
            .unwrap_or(Value::Undefined);
        if let Some(parent) = self.node(parent) {
            parent.children.borrow_mut().insert(guid.clone());
        }
        let node = Rc::new_cyclic(|node| Node {
            state: State::create(self, &kind, node, &initializer),
            guid: guid.clone(),
            initializer,
            parent: RefCell::new(parent.to_owned()),
            children: RefCell::default(),
            collected: Cell::new(false),
        });
        self.objects.borrow_mut().insert(guid, node);
    }

    fn adopt(&self, parent: &str, child: &str) {
        let Some(node) = self.node(child) else { return };
        let old = node.parent.replace(parent.to_owned());
        if let Some(old) = self.node(&old) {
            old.children.borrow_mut().remove(child);
        }
        if let Some(parent) = self.node(parent) {
            parent.children.borrow_mut().insert(child.to_owned());
        }
    }

    fn dispose(&self, guid: &str, collected: bool) {
        let mut left = vec![guid.to_owned()];
        while let Some(guid) = left.pop() {
            let Some(node) = self.objects.borrow_mut().remove(&guid) else {
                continue;
            };
            if let Some(parent) = self.node(&node.parent.borrow()) {
                parent.children.borrow_mut().remove(&guid);
            }
            node.collected.set(collected);
            left.extend(node.children.take());
        }
    }

    /// The driver has gone: what waits for it is told so, and what it held is closed.
    pub(super) fn close(&self) {
        self.outgoing.replace(None);
        for (_, Pending { api, answer }) in self.pending.take() {
            answer.settle(Err(CallError::target_closed(api)));
        }
        for node in self.objects.take().into_values() {
            node.state.close();
        }
    }
}

fn settled(outcome: Result<Value, CallError>) -> Answer {
    let task = Task::pending();
    task.settle(outcome);
    task
}

/// The promise of a call as its method returns it, `read` taking the result out of the answer.
pub(super) fn reply<T: Clone + 'static>(
    answer: Answer,
    read: impl FnOnce(Value) -> Result<T, AppError> + 'static,
) -> Reply<T> {
    start(async move { read(answer.await?) })
}

/// A call whose result nobody reads.
pub(super) fn done(answer: Answer) -> Reply<()> {
    reply(answer, |_| Ok(()))
}
