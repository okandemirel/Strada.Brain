//! Hands the framework knowledge store to its consumer only once the boot sync has settled
//! (`core/framework-store-handoff.ts`).

use std::cell::RefCell;
use std::rc::Rc;

/// The sync's outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameworkSyncOutcome<S> {
    /// The store, when it could be opened.
    pub store: Option<S>,
    /// Why the sync failed, when it did.
    pub failure: Option<String>,
}

type Consumer<S> = Rc<dyn Fn(&FrameworkSyncOutcome<S>)>;

struct State<S> {
    outcome: Option<Rc<FrameworkSyncOutcome<S>>>,
    consumer: Option<Consumer<S>>,
}

/// The hand-off: the first settlement wins, and the consumer never sees an unsynced store.
pub struct FrameworkStoreHandoff<S> {
    state: RefCell<State<S>>,
}

impl<S> Default for FrameworkStoreHandoff<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> FrameworkStoreHandoff<S> {
    pub fn new() -> Self {
        Self {
            state: RefCell::new(State {
                outcome: None,
                consumer: None,
            }),
        }
    }

    /// True once the sync has succeeded or failed.
    pub fn settled(&self) -> bool {
        self.state.borrow().outcome.is_some()
    }

    /// Records the outcome. Later calls are ignored.
    pub fn settle(&self, outcome: FrameworkSyncOutcome<S>) {
        let (outcome, consumer) = {
            let mut state = self.state.borrow_mut();
            if state.outcome.is_some() {
                return;
            }
            let outcome = Rc::new(outcome);
            state.outcome = Some(outcome.clone());
            (outcome, state.consumer.clone())
        };
        if let Some(consumer) = consumer {
            consumer(&outcome);
        }
    }

    /// Registers the consumer. It runs when the sync settles, at once if it already has.
    pub fn on_settled(&self, consumer: impl Fn(&FrameworkSyncOutcome<S>) + 'static) {
        let consumer: Consumer<S> = Rc::new(consumer);
        let outcome = {
            let mut state = self.state.borrow_mut();
            state.consumer = Some(consumer.clone());
            state.outcome.clone()
        };
        if let Some(outcome) = outcome {
            consumer(&outcome);
        }
    }
}
