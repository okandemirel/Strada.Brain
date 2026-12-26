//! A queue over its own `daemon.db`, with the events it emitted.

#![allow(dead_code, clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_js::json::{Object, Value};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::TempDir;
use sb_rt::Emit;

pub const TIMEOUT_MINUTES: f64 = 30.0;
pub const TIMEOUT_MS: u64 = 30 * 60 * 1000;

#[derive(Default)]
pub struct Events(pub RefCell<Vec<DaemonEvent>>);

impl Emit<DaemonEvent> for Events {
    fn emit(&self, event: &DaemonEvent) {
        self.0.borrow_mut().push(event.clone());
    }
}

pub struct World {
    pub storage: Rc<DaemonStorage>,
    pub queue: Rc<ApprovalQueue>,
    pub events: Rc<Events>,
    _dir: TempDir,
}

impl World {
    pub fn new() -> World {
        let dir = TempDir::new().unwrap();
        let db = sb_sqlite::Db::spawn().unwrap();
        let storage = Rc::new(DaemonStorage::new(db, dir.join("daemon.db")));
        storage.initialize().unwrap();
        let events = Rc::new(Events::default());
        let queue = Rc::new(ApprovalQueue::new(
            Rc::clone(&storage),
            TIMEOUT_MINUTES,
            Some(events.clone()),
        ));
        World {
            storage,
            queue,
            events,
            _dir: dir,
        }
    }
}

pub fn params(entries: &[(&str, &str)]) -> Object {
    let mut out = Object::new();
    for (key, value) in entries {
        out.insert(*key, Value::String((*value).into()));
    }
    out
}

/// Runs `body` with a clock that stands still until it is moved.
pub fn frozen(body: impl FnOnce() + 'static) {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        body();
    })
    .unwrap();
}
