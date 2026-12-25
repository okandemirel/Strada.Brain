//! What `chokidar` does between noticing an event and emitting it (`_emit` and `_throttle`).

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use sb_rt::set_timeout;

use super::{EventSink, WatchEvent};

/// `atomic`: how long an `unlink` is held back.
const ATOMIC_MS: f64 = 100.0;
/// One `change` of a path in this time.
const CHANGE_MS: f64 = 50.0;
/// One removal of a path in this time.
const REMOVE_MS: f64 = 100.0;

pub(super) struct Gate {
    sink: EventSink,
    closed: Cell<bool>,
    /// The held `unlink`s, in the order they came.
    pending: RefCell<Vec<String>>,
    changed: RefCell<HashSet<String>>,
    removed: RefCell<HashSet<String>>,
}

impl Gate {
    pub(super) fn new(sink: EventSink) -> Rc<Self> {
        Rc::new(Gate {
            sink,
            closed: Cell::new(false),
            pending: RefCell::default(),
            changed: RefCell::default(),
            removed: RefCell::default(),
        })
    }

    pub(super) fn close(&self) {
        self.closed.set(true);
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed.get()
    }

    /// Emits without holding anything back.
    pub(super) fn emit(&self, event: WatchEvent) {
        if !self.closed.get() {
            (self.sink)(event);
        }
    }

    /// `_emit`: an `add` within the time of a held `unlink` replaces it as a `change`, and the
    /// first timer to run lets every held `unlink` go.
    pub(super) fn pass(self: &Rc<Self>, event: WatchEvent) {
        if self.closed.get() {
            return;
        }
        let event = match event {
            WatchEvent::Unlink(path) => {
                let mut pending = self.pending.borrow_mut();
                if !pending.contains(&path) {
                    pending.push(path);
                }
                drop(pending);
                let gate = self.clone();
                set_timeout(ATOMIC_MS, move || {
                    for path in gate.pending.take() {
                        gate.emit(WatchEvent::Unlink(path));
                    }
                });
                return;
            }
            WatchEvent::Add(path) => {
                let held = self.pending.borrow().iter().position(|p| *p == path);
                match held {
                    Some(at) => {
                        self.pending.borrow_mut().remove(at);
                        WatchEvent::Change(path)
                    }
                    None => WatchEvent::Add(path),
                }
            }
            other => other,
        };
        if let WatchEvent::Change(path) = &event {
            if !self.changed.borrow_mut().insert(path.clone()) {
                return;
            }
            let (gate, path) = (self.clone(), path.clone());
            set_timeout(CHANGE_MS, move || {
                gate.changed.borrow_mut().remove(&path);
            });
        }
        self.emit(event);
    }

    /// `_remove`: whether the removal of `path` is taken. One that is not leaves the path tracked.
    pub(super) fn takes_removal(self: &Rc<Self>, path: &str) -> bool {
        if !self.removed.borrow_mut().insert(path.to_owned()) {
            return false;
        }
        let (gate, path) = (self.clone(), path.to_owned());
        set_timeout(REMOVE_MS, move || {
            gate.removed.borrow_mut().remove(&path);
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sb_rt::sleep;

    type Seen = Rc<RefCell<Vec<String>>>;

    fn gate() -> (Rc<Gate>, Seen) {
        let seen = Seen::default();
        let log = seen.clone();
        let gate = Gate::new(Rc::new(move |event| {
            log.borrow_mut().push(match event {
                WatchEvent::Add(path) => format!("add {path}"),
                WatchEvent::Change(path) => format!("change {path}"),
                WatchEvent::Unlink(path) => format!("unlink {path}"),
                _ => "other".to_owned(),
            });
        }));
        (gate, seen)
    }

    fn add(path: &str) -> WatchEvent {
        WatchEvent::Add(path.to_owned())
    }

    fn change(path: &str) -> WatchEvent {
        WatchEvent::Change(path.to_owned())
    }

    fn unlink(path: &str) -> WatchEvent {
        WatchEvent::Unlink(path.to_owned())
    }

    #[test]
    fn an_add_replaces_a_held_unlink_as_a_change() {
        sb_rt::run(async {
            let (gate, seen) = gate();
            gate.pass(unlink("a"));
            sleep(10.0).await;
            gate.pass(add("a"));
            gate.pass(add("b"));
            sleep(200.0).await;
            assert_eq!(*seen.borrow(), ["change a", "add b"]);
        })
        .unwrap();
    }

    #[test]
    fn the_first_timer_lets_every_held_unlink_go() {
        sb_rt::run(async {
            let (gate, seen) = gate();
            gate.pass(unlink("b"));
            let taken = Rc::new(RefCell::new(Vec::new()));
            // Set right after the first timer, so it runs right after it.
            let (at_first, log) = (taken.clone(), seen.clone());
            set_timeout(ATOMIC_MS, move || {
                *at_first.borrow_mut() = log.borrow().clone()
            });
            sleep(40.0).await;
            gate.pass(unlink("a"));
            sleep(250.0).await;
            assert_eq!(*taken.borrow(), ["unlink b", "unlink a"]);
            assert_eq!(*seen.borrow(), ["unlink b", "unlink a"]);
        })
        .unwrap();
    }

    #[test]
    fn one_change_of_a_path_in_fifty_milliseconds() {
        sb_rt::run(async {
            let (gate, seen) = gate();
            gate.pass(change("a"));
            gate.pass(change("a"));
            gate.pass(change("b"));
            // A replaced `unlink` counts as a `change` too.
            gate.pass(unlink("a"));
            gate.pass(add("a"));
            assert_eq!(*seen.borrow(), ["change a", "change b"]);
            sleep(80.0).await;
            gate.pass(change("a"));
            assert_eq!(*seen.borrow(), ["change a", "change b", "change a"]);
        })
        .unwrap();
    }

    #[test]
    fn one_removal_of_a_path_in_a_hundred_milliseconds() {
        sb_rt::run(async {
            let (gate, _) = gate();
            assert!(gate.takes_removal("a"));
            assert!(!gate.takes_removal("a"));
            assert!(gate.takes_removal("b"));
            sleep(150.0).await;
            assert!(gate.takes_removal("a"));
        })
        .unwrap();
    }

    #[test]
    fn nothing_leaves_a_closed_gate() {
        sb_rt::run(async {
            let (gate, seen) = gate();
            gate.pass(unlink("a"));
            gate.close();
            gate.pass(add("b"));
            sleep(150.0).await;
            assert!(seen.borrow().is_empty());
        })
        .unwrap();
    }
}
