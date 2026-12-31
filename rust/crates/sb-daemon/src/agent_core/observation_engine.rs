//! `agent-core/observation-engine.ts`.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use sb_js::JsString;
use sb_rt::date_now;

use super::observation_types::{AgentObservation, Observer};

/// Similar observations within this period are suppressed.
const DEDUP_WINDOW_MS: f64 = 60_000.0;
const MAX_HISTORY: usize = 100;
const MAX_PENDING_INJECTIONS: usize = 100;

struct Deferred {
    id: String,
    observation: AgentObservation,
    recheck_at: f64,
}

#[derive(Default)]
pub struct ObservationEngine {
    observers: RefCell<Vec<Rc<dyn Observer>>>,
    recent_hashes: RefCell<HashMap<JsString, f64>>,
    history: RefCell<VecDeque<AgentObservation>>,
    pending_injections: RefCell<VecDeque<AgentObservation>>,
    /// In the order the ids were first deferred.
    deferred: RefCell<Vec<Deferred>>,
}

impl ObservationEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// A synthetic observation for the next collect.
    pub fn inject(&self, observation: AgentObservation) {
        let mut pending = self.pending_injections.borrow_mut();
        if pending.len() >= MAX_PENDING_INJECTIONS {
            pending.pop_front();
        }
        pending.push_back(observation);
    }

    /// The observation comes back from `collect()` once `defer_minutes` have passed.
    pub fn defer(&self, observation: AgentObservation, defer_minutes: f64) {
        let recheck_at = date_now() + defer_minutes * 60_000.0;
        let mut deferred = self.deferred.borrow_mut();
        let id = observation.id.clone();
        let entry = Deferred {
            id,
            observation,
            recheck_at,
        };
        match deferred.iter_mut().find(|held| held.id == entry.id) {
            Some(held) => *held = entry,
            None => deferred.push(entry),
        }
    }

    pub fn register(&self, observer: Rc<dyn Observer>) {
        self.observers.borrow_mut().push(observer);
    }

    fn observers(&self) -> Vec<Rc<dyn Observer>> {
        self.observers.borrow().clone()
    }

    pub fn start(&self) {
        for observer in self.observers() {
            observer.start();
        }
    }

    pub fn stop(&self) {
        for observer in self.observers() {
            observer.stop();
        }
    }

    /// Tells every observer that tracks the user that they were just active.
    pub fn record_user_activity(&self) {
        for observer in self.observers() {
            observer.record_activity();
        }
    }

    /// Everything pending, deduplicated, highest priority first.
    pub fn collect(&self) -> Vec<AgentObservation> {
        let now = date_now();

        // The deferred items whose time has passed.
        {
            let mut pending = self.pending_injections.borrow_mut();
            self.deferred.borrow_mut().retain(|entry| {
                let due = now >= entry.recheck_at;
                if due {
                    pending.push_back(entry.observation.clone());
                }
                !due
            });
        }

        let mut all: Vec<AgentObservation> =
            self.pending_injections.borrow_mut().drain(..).collect();

        for observer in self.observers() {
            // A failing observer is skipped.
            if let Ok(observations) = observer.collect() {
                all.extend(observations);
            }
        }

        let mut recent = self.recent_hashes.borrow_mut();
        recent.retain(|_, ts| now - *ts <= DEDUP_WINDOW_MS);

        all.retain(|observation| {
            let mut hash = JsString::from(format!("{}:", observation.source.as_str()));
            hash.push(&observation.summary.slice(0, Some(100)));
            match recent.get(&hash) {
                Some(&seen) if seen != 0.0 && now - seen < DEDUP_WINDOW_MS => false,
                _ => {
                    recent.insert(hash, now);
                    true
                }
            }
        });

        sb_js::sort_by(&mut all, |a, b| b.priority - a.priority);

        let mut history = self.history.borrow_mut();
        history.extend(all.iter().cloned());
        while history.len() > MAX_HISTORY {
            history.pop_front();
        }

        all
    }

    /// `getHistory(limit)`: the newest `limit`; all of them for 0, as `slice(-0)` answers.
    pub fn get_history(&self, limit: usize) -> Vec<AgentObservation> {
        let history = self.history.borrow();
        let skip = if limit == 0 {
            0
        } else {
            history.len().saturating_sub(limit)
        };
        history.iter().skip(skip).cloned().collect()
    }

    pub fn get_observer_count(&self) -> usize {
        self.observers.borrow().len()
    }
}
