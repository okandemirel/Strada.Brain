//! What the worlds of `edges.ts` need besides the steps of every world: a logger that throws,
//! a database that fails, calls that meet, and the microtask turn things are heard in.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_daemon::daemon::deployment::deployment_types::DeployError;
use sb_daemon::daemon::error::DaemonError;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_js::json::Value;
use sb_replay::object;
use sb_rt::{Bus, BusListener, Handled, Hooks, sleep, start};

use super::{
    Attempt, World, as_object, attempt, done, member, number_of, ok, string, text, thrown,
};

pub const EDGES: &str = "edges.json";

/// The parts of log messages the world's logger throws at.
pub fn refuses(input: &Value) -> Vec<String> {
    let parts = member(input, "refuses").and_then(Value::as_array);
    parts.into_iter().flatten().map(string).collect()
}

/// A limit; the fixture writes the ones JSON has no number for as `$js`.
pub fn limit(value: &Value) -> Option<f64> {
    match member(value, "$js").map(string).as_deref() {
        Some("NaN") => Some(f64::NAN),
        Some("Infinity") => Some(f64::INFINITY),
        _ => number_of(value),
    }
}

/// Approves every request as it is announced.
pub fn approve_at_once(
    bus: &Rc<Bus<DaemonEvent>>,
    queue: &Rc<ApprovalQueue>,
) -> BusListener<DaemonEvent> {
    let queue = Rc::clone(queue);
    let listener: BusListener<DaemonEvent> = Rc::new(move |event| {
        if let DaemonEvent::DaemonApprovalRequested(event) = event {
            queue.approve(&event.approval_id, Some("at once")).unwrap();
        }
        Handled::Done(Ok(()))
    });
    bus.on("daemon:approval_requested", &listener);
    listener
}

/// What escapes to the process stands among the events.
pub fn hooks(events: &Rc<RefCell<Vec<Value>>>) -> Hooks {
    let report = |name: &'static str| {
        let events = Rc::clone(events);
        move |message: &str| {
            let entry = object([("event", text(name)), ("message", text(message))]);
            events.borrow_mut().push(entry);
        }
    };
    let (rejection, uncaught) = (report("unhandledRejection"), report("uncaughtException"));
    Hooks {
        rejection: Box::new(move |_, thrown| rejection(&thrown.0)),
        uncaught: Box::new(move |thrown| uncaught(&thrown.0)),
    }
}

fn decided(result: Result<(), DaemonError>) -> Attempt {
    match result.map_err(AppError::from) {
        Ok(()) => done(),
        Err(error) => thrown(&error.name, &error.message),
    }
}

impl World {
    /// Makes the call; in an edge world the turn its promise was heard in is noted.
    pub async fn timed<T: Clone + 'static>(
        &self,
        call: LocalFuture<'static, Result<T, DeployError>>,
        value: impl FnOnce(T) -> Attempt,
    ) -> Attempt {
        if self.edges {
            self.logs.turns.restart();
        }
        let result = start(call).await;
        let turn = self.logs.turns.value();
        let mut found = attempt(result, value);
        if self.edges {
            found.push(("tick", turn));
        }
        found
    }

    fn decide(&self, id: &str, decision: &str, by: Option<&str>) -> Result<(), DaemonError> {
        match decision {
            "approve" => self.queue.approve(id, by),
            _ => self.queue.deny(id, by),
        }
        .map(|_| ())
    }

    /// The steps that are taken in edge worlds only.
    pub async fn edge_step(&self, step: &[Value]) -> Attempt {
        let arg = |i: usize| step.get(i).cloned().unwrap_or(Value::Null);
        let said = |i: usize| arg(i).as_str().map(|s| s.to_string_lossy());
        match string(&step[0]).as_str() {
            "release" => {
                std::fs::write(format!("{}/release", self.root), "").unwrap();
                self.settled().await;
                done()
            }
            "query" => {
                let (sql, connection) = (said(1).unwrap(), self.storage.get_database().unwrap());
                let rows = self
                    .storage
                    .db()
                    .with(&connection, move |c| sb_sqlite::all(c, &sql, &[]))
                    .unwrap();
                ok(Value::Array(rows.into_iter().map(Value::Object).collect()))
            }
            "sql" => self.sql(said(1).unwrap()),
            "close" => {
                let connection = self.storage.get_database().unwrap();
                self.storage.db().close(&connection).unwrap();
                done()
            }
            "decide" => {
                self.logs.turns.restart();
                let pending = match self.queue.get_pending() {
                    Ok(pending) => pending,
                    Err(error) => return decided(Err(error)),
                };
                let by = said(2);
                let result = self.decide(&pending[0].id, &said(1).unwrap(), by.as_deref());
                sleep(50.0).await;
                decided(result)
            }
            "decideAll" => {
                let pending = self.queue.get_pending().unwrap();
                self.logs.turns.restart();
                for entry in pending {
                    let by = said(2);
                    self.decide(&entry.id, &said(1).unwrap(), by.as_deref())
                        .unwrap();
                }
                sleep(50.0).await;
                self.settled().await;
                done()
            }
            "together" => {
                let mut calls = Vec::new();
                for step in arg(1).as_array().unwrap() {
                    let (this, step) = (self.me.upgrade().unwrap(), step.clone());
                    calls.push(start(async move {
                        as_object(this.step(step.as_array().unwrap()).await)
                    }));
                }
                let mut inner = Vec::new();
                for call in calls {
                    inner.push(call.await);
                }
                vec![("inner", Value::Array(inner))]
            }
            "checkFor" => {
                self.logs.turns.restart();
                let check = start(self.checker.check_readiness(false));
                sleep(number_of(&arg(1)).unwrap()).await;
                ok(text(match check.peek() {
                    None => "waiting",
                    Some(Ok(_)) => "settled",
                    Some(Err(_)) => "refused",
                }))
            }
            other => panic!("unknown step {other}"),
        }
    }
}
